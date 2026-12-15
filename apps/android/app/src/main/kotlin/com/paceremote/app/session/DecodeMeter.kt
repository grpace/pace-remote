package com.paceremote.app.session

import android.os.Debug
import android.os.SystemClock
import android.util.Log
import java.util.concurrent.atomic.AtomicInteger

/**
 * How long each frame takes from being handed to the decoder to its
 * picture going to the screen, said in the log every few seconds with
 * how much the app allocated meanwhile: the numbers a decoder change is
 * judged by on a device (`adb logcat -s pace`).
 *
 * `shown` is called on one thread at a time (the decoder's own, or the
 * presenter's when the picture is drawn through it); the counts from any.
 */
internal class DecodeMeter {
    /** Decoders started, and new picture sizes the running one took in place. */
    val started = AtomicInteger()
    val kept = AtomicInteger()

    private val delays = LongArray(SAMPLES)
    private val sorted = LongArray(SAMPLES)
    private var count = 0
    private var shown = 0
    private var since = 0L
    private var allocatedAt = -1L
    private var collectedAt = -1L

    /** A picture went to the screen, from a frame handed to the decoder at `queuedNs` (elapsedRealtimeNanos). */
    fun shown(queuedNs: Long) {
        val now = SystemClock.elapsedRealtimeNanos()
        if (since == 0L) {
            since = now
            allocatedAt = stat("art.gc.bytes-allocated")
            collectedAt = stat("art.gc.gc-count")
        }
        if (count < SAMPLES) delays[count++] = now - queuedNs
        shown++
        if (now - since >= PERIOD_NS) report(now)
    }

    private fun report(now: Long) {
        val seconds = (now - since) / 1e9
        System.arraycopy(delays, 0, sorted, 0, count)
        java.util.Arrays.sort(sorted, 0, count)
        fun at(q: Double) = if (count == 0) 0.0 else sorted[((count - 1) * q).toInt()] / 1e6
        val allocated = stat("art.gc.bytes-allocated")
        val collected = stat("art.gc.gc-count")
        Log.i(
            "pace",
            "decode: %d pictures in %.1f s, queued to shown p50 %.1f ms p95 %.1f ms max %.1f ms; decoders started %d, new sizes kept %d; allocated %d KB/s, %d GCs".format(
                shown, seconds, at(0.5), at(0.95), at(1.0), started.get(), kept.get(),
                ((allocated - allocatedAt) / 1024 / seconds).toLong(), collected - collectedAt,
            ),
        )
        since = now
        allocatedAt = allocated
        collectedAt = collected
        count = 0
        shown = 0
    }

    private fun stat(name: String): Long = Debug.getRuntimeStat(name)?.toLongOrNull() ?: 0L

    private companion object {
        const val SAMPLES = 1024
        const val PERIOD_NS = 5_000_000_000L
    }
}
