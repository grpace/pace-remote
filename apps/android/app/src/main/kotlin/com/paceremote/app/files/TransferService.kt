package com.paceremote.app.files

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import com.paceremote.app.MainActivity
import com.paceremote.app.R
import uniffi.pace_client.TransferInfo
import uniffi.pace_client.TransferPhase
import uniffi.pace_client.transfersNotice

/**
 * Keeps a file transfer going while the phone is locked or another app is
 * in front. Android stops a background app's network and CPU soon after
 * the screen goes off, so while anything moves this runs as a foreground
 * service, with a notification saying what, and holds the CPU and Wi-Fi
 * awake. It ends as soon as nothing moves.
 *
 * A transfer waiting for the person (a name that clashes) holds nothing
 * awake: it waits until they come back.
 */
class TransferService : Service() {
    private var wake: PowerManager.WakeLock? = null
    private var wifi: WifiManager.WifiLock? = null
    private var shown = 0L

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        live = this
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, "File Transfers", NotificationManager.IMPORTANCE_LOW).apply {
                description = "What is moving between this device and your computers."
                setShowBadge(false)
            },
        )
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Android requires this within seconds of being started, even when
        // the transfer has already ended.
        val notification = notification()
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(NOTIFICATION, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } else {
            startForeground(NOTIFICATION, notification)
        }
        hold()
        if (busy.isEmpty()) finish()
        return START_NOT_STICKY
    }

    /** Android's limit on this kind of service (six hours a day) was reached. */
    override fun onTimeout(startId: Int, fgsType: Int) {
        Log.w(TAG, "Android ended the background transfer's time; it carries on when the app is opened")
        finish()
    }

    override fun onDestroy() {
        live = null
        release()
        super.onDestroy()
    }

    private fun hold() {
        if (wake == null) {
            wake = getSystemService(PowerManager::class.java)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "PaceRemote:transfer")
                .apply {
                    setReferenceCounted(false)
                    acquire(HOLD_MS)
                }
        }
        if (wifi == null) {
            wifi = runCatching {
                @Suppress("DEPRECATION")
                applicationContext.getSystemService(WifiManager::class.java)
                    .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "PaceRemote:transfer")
                    .apply {
                        setReferenceCounted(false)
                        acquire()
                    }
            }.getOrNull()
        }
    }

    private fun release() {
        wake?.takeIf { it.isHeld }?.release()
        wake = null
        wifi?.takeIf { it.isHeld }?.release()
        wifi = null
    }

    private fun finish() {
        release()
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    /** Says what moves now, at most once a second, which is all Android shows. */
    private fun update() {
        val now = SystemClock.elapsedRealtime()
        if (now - shown < 1000) return
        shown = now
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION, notification())
    }

    private fun notification(): Notification {
        val moving = busy.values.flatten()
        val total = moving.sumOf { it.total.toLong() }
        val done = moving.sumOf { it.bytes.toLong() }
        // The title and the line under it, as every phone says them.
        val (title, line) = transfersNotice(moving).let { it[0] to it[1] }
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_transfer)
            .setContentTitle(title)
            .setContentText(line)
            .setProgress(1000, if (total > 0) (done * 1000 / total).toInt() else 0, total <= 0)
            .setContentIntent(open)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .build()
    }

    companion object {
        private const val TAG = "PaceRemote"
        private const val CHANNEL = "transfers"
        private const val NOTIFICATION = 7
        /** The most the CPU is held awake without a word from the transfer. */
        private const val HOLD_MS = 6 * 60 * 60 * 1000L

        private val MOVING = setOf(
            TransferPhase.WAITING,
            TransferPhase.PREPARING,
            TransferPhase.MOVING,
            TransferPhase.RECONNECTING,
        )

        /** What moves, by the Files tab it belongs to. Touched on the main thread only. */
        private val busy = LinkedHashMap<Any, List<TransferInfo>>()
        private var live: TransferService? = null

        /** Asked for since the last time nothing moved: Android's no is not asked again. */
        private var asked = false

        /** A Files tab's transfers as they are now; none when it closes. */
        fun report(context: Context, owner: Any, transfers: List<TransferInfo>) {
            val moving = transfers.filter { it.phase in MOVING }
            if (moving.isEmpty()) busy.remove(owner) else busy[owner] = moving
            val service = live
            if (busy.isEmpty()) asked = false
            when {
                busy.isEmpty() -> service?.finish()
                service != null -> service.update()
                !asked -> {
                    asked = true
                    val app = context.applicationContext
                    // Refused while the app is in the background: the
                    // transfer goes on for as long as Android lets it.
                    runCatching { app.startForegroundService(Intent(app, TransferService::class.java)) }
                        .onFailure { Log.i(TAG, "no foreground service for this transfer: $it") }
                }
            }
        }
    }
}
