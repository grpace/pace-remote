package com.paceremote.app.session

import android.media.MediaCodec
import android.os.Build
import android.view.Choreographer
import androidx.annotation.RequiresApi
import com.paceremote.app.mainHandler
import uniffi.pace_client.PresentPacer

/**
 * When each decoded picture is shown: the shared core's present pacer
 * (`pace_client::Pacer`), locked to the display's refresh, for the presets
 * that favor motion.
 *
 * A picture is released to its surface with the time it is due
 * (`releaseOutputBuffer(index, timestamp)`), which the system holds it to,
 * or at once when it is not early; the presenter's own drawing carries the
 * same time (`eglPresentationTimeANDROID`). On Android 13 and later the
 * refresh comes from Choreographer's frame timelines: the pacer works to
 * each refresh's deadline, and the time handed over is half a refresh
 * before the moment that refresh is on the glass, so the system shows the
 * picture on that one and no other. Earlier, the pacer's times are not
 * locked to a refresh and are handed over as they are.
 */
class Pacing {
    private val pacer = PresentPacer(false)

    @Volatile
    var on = false
        private set

    /** The time on the glass less the deadline the pacer works to; 0 until a refresh is known. */
    @Volatile
    private var toGlassNs = 0L

    @Volatile
    private var periodNs = 0L

    /** Pacing on or off: on for the presets that favor motion (`Session.smoothPresents`). */
    fun set(value: Boolean) {
        if (value == on) return
        on = value
        pacer.setOn(value)
        mainHandler.post { if (value) listen() else stop() }
    }

    /** When a picture decoded now, captured at `captureUs` on the computer, is due, in `System.nanoTime()`'s clock, or 0 to show it at once. */
    fun dueNs(captureUs: Long): Long {
        if (!on) return 0
        val now = System.nanoTime()
        val due = pacer.arrived(now, captureUs.toULong())
        val at = if (toGlassNs > 0) due + toGlassNs - periodNs / 2 else due
        return if (due <= now || at <= now) 0 else at
    }

    /**
     * Releases picture `index` to its surface, at its time. False when the
     * codec refused it. One shown at once says now: with no time of its own
     * a picture goes with its presentation time, which counts the device's
     * sleep and so lies hours ahead of the clock surfaces go by, and a
     * surface shows every picture whose time makes no sense to it, one a
     * refresh. Those that come together after a radio's silence would then
     * be played out, and the screen stay that far behind.
     */
    fun release(codec: MediaCodec, index: Int, captureUs: Long): Boolean = runCatching {
        codec.releaseOutputBuffer(index, dueNs(captureUs).takeIf { it > 0 } ?: System.nanoTime())
    }.isSuccess

    // Main thread from here on.

    private var listening = false

    private var listener: Any? = null

    private fun listen() {
        if (listening || Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        listening = true
        val vsync = (listener as? Vsync) ?: Vsync().also { listener = it }
        vsync.post()
    }

    private fun stop() {
        if (!listening) return
        listening = false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) (listener as? Vsync)?.remove()
    }

    /** Each refresh's deadline and time on the glass, from Choreographer's frame timelines. */
    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private inner class Vsync : Choreographer.VsyncCallback {
        fun post() = Choreographer.getInstance().postVsyncCallback(this)

        fun remove() = Choreographer.getInstance().removeVsyncCallback(this)

        override fun onVsync(data: Choreographer.FrameData) {
            val lines = data.frameTimelines
            val now = data.preferredFrameTimeline
            if (lines.size >= 2) {
                val period = lines[1].expectedPresentationTimeNanos - lines[0].expectedPresentationTimeNanos
                if (period > 0) {
                    periodNs = period
                    toGlassNs = now.expectedPresentationTimeNanos - now.deadlineNanos
                    pacer.vsync(now.deadlineNanos, period)
                }
            }
            if (listening) post()
        }
    }
}
