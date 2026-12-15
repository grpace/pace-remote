package com.paceremote.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import uniffi.pace_client.KitNotice
import uniffi.pace_client.inviteListeningWords

/**
 * Keeps an invite that asks first listening while the app is out of sight
 * (`Flow.listens`), so an owner who leaves to send the link still hears
 * their guest knock. Android stops a background app's network soon after
 * the screen goes off, so while one waits this runs as a foreground
 * service with a quiet notification saying so; a guest asking is a
 * notification of its own, with Let In and Turn Away. It ends as soon as
 * nothing listens: the invite was used, ended or ran out.
 */
class GuestService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        channels(this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Android requires this within seconds of being started, even when
        // nothing listens any more.
        val notification = ongoing(this)
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(ONGOING, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        } else {
            startForeground(ONGOING, notification)
        }
        if (listening.isEmpty()) finish()
        return START_NOT_STICKY
    }

    private fun finish() {
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    companion object {
        private const val TAG = "PaceRemote"
        private const val WAITING = "guest-waiting"
        private const val KNOCKS = "guest-knocks"
        private const val ONGOING = 11
        /** What a notification's Let In or Turn Away asks of the app. */
        const val ANSWER = "com.paceremote.app.ANSWER_GUEST"
        const val KEY = "key"
        const val PRESS = "press"

        /** The computers whose invites the app listens for now. */
        private var listening = emptyList<String>()

        private fun channels(context: Context) {
            val manager = context.getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(
                NotificationChannel(WAITING, "Waiting for a Guest", NotificationManager.IMPORTANCE_LOW).apply {
                    description = "While an invite waits to be used, so its guest can ask to come in."
                    setShowBadge(false)
                },
            )
            manager.createNotificationChannel(
                NotificationChannel(KNOCKS, "Guests Asking to Come In", NotificationManager.IMPORTANCE_HIGH).apply {
                    description = "A guest using your invite, to let in or turn away."
                },
            )
        }

        private fun open(context: Context): PendingIntent = PendingIntent.getActivity(
            context,
            0,
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

        private fun ongoing(context: Context): Notification {
            val words = inviteListeningWords(listening)
            return Notification.Builder(context, WAITING)
                .setSmallIcon(R.drawable.ic_guest)
                .setContentTitle(words.getOrNull(0))
                .setContentText(words.getOrNull(1))
                .setContentIntent(open(context))
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .build()
        }

        /**
         * Listens while `computers` have invites that ask first, and stops
         * once none has. Called while the app is in front, as Android
         * requires of a service it lets start.
         */
        fun follow(context: Context, computers: List<String>) {
            if (computers == listening) return
            val was = listening
            listening = computers
            when {
                computers.isNotEmpty() && was.isEmpty() -> runCatching {
                    context.startForegroundService(Intent(context, GuestService::class.java))
                }.onFailure { Log.w(TAG, "can't keep listening for a guest: $it") }
                computers.isNotEmpty() -> runCatching {
                    context.getSystemService(NotificationManager::class.java).notify(ONGOING, ongoing(context))
                }
                else -> context.stopService(Intent(context, GuestService::class.java))
            }
        }

        /** The notification's number for a notice's key. */
        private fun idOf(key: String) = 1000 + (key.hashCode() and 0xffff)

        /**
         * Says a guest asking to come in as a notification, for an owner
         * whose app is out of sight: the core's words, a tap that opens
         * the invite, and the answers the flow that heard it offers.
         */
        fun knock(context: Context, notice: KitNotice) {
            channels(context)
            val builder = Notification.Builder(context, KNOCKS)
                .setSmallIcon(R.drawable.ic_guest)
                .setContentTitle(notice.title)
                .setContentText(notice.detail)
                .setStyle(Notification.BigTextStyle().bigText(notice.detail))
                .setCategory(Notification.CATEGORY_CALL)
                .setContentIntent(answer(context, notice.key, ""))
                .setAutoCancel(true)
            for (answer in notice.answers) {
                val action = Notification.Action.Builder(null, answer.label, answer(context, notice.key, answer.id))
                // Letting someone in waits for the phone's unlock.
                if (Build.VERSION.SDK_INT >= 31 && answer.unlocks) action.setAuthenticationRequired(true)
                builder.addAction(action.build())
            }
            runCatching {
                context.getSystemService(NotificationManager::class.java).notify(idOf(notice.key), builder.build())
            }.onFailure { Log.w(TAG, "can't say a guest is asking: $it") }
        }

        /** Takes back what `knock` said under this key. */
        fun withdraw(context: Context, key: String) {
            if (!key.startsWith("guest-asking:")) return
            context.getSystemService(NotificationManager::class.java).cancel(idOf(key))
        }

        /** Opens the app to answer: pressing `press` on the flow that said `key`, or only opening it. */
        private fun answer(context: Context, key: String, press: String): PendingIntent = PendingIntent.getActivity(
            context,
            idOf(key) * 4 + when {
                press.isEmpty() -> 0
                press.startsWith("in:") -> 1
                else -> 2
            },
            Intent(context, MainActivity::class.java)
                .setAction(ANSWER)
                .putExtra(KEY, key)
                .putExtra(PRESS, press)
                .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }
}
