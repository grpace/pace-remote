package com.paceremote.app.session

import android.graphics.Bitmap
import android.os.Handler
import android.os.HandlerThread
import android.os.Process
import android.util.Log
import android.view.PixelCopy
import android.view.Surface
import uniffi.pace_client.Device
import uniffi.pace_client.PixelOrder
import uniffi.pace_client.TakenPicture
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicInteger

/**
 * Copies a session's picture for its computer's card (`pace_client::pictures`,
 * which decides when, and what may be kept).
 *
 * The copy is of the surface the decoder draws onto: the computer's whole
 * picture whatever part of it is in view, and nothing of the app's, whose
 * controls are in other surfaces. The system copies and scales it on the
 * GPU (`PixelCopy`), and everything else happens on a thread of this
 * object's own, so neither the decoder nor what presents waits for it.
 */
object PictureCopier {
    private val handler by lazy {
        Handler(HandlerThread("pace-last-picture", Process.THREAD_PRIORITY_BACKGROUND).apply { start() }.looper)
    }

    /** Copies asked for whose picture has not been handed over yet. */
    private val under = AtomicInteger()

    /** Copies the picture of `size` on `from`, and hands it to `keep`. `leaving`: the surface may go at once, so it is asked for now, from here. */
    fun copy(from: Surface, size: Pair<Int, Int>, leaving: Boolean, keep: (TakenPicture) -> Unit) {
        under.incrementAndGet()
        if (leaving) ask(from, size, keep) else handler.post { ask(from, size, keep) }
    }

    private fun ask(from: Surface, size: Pair<Int, Int>, keep: (TakenPicture) -> Unit) {
        // Half each way is the mean of every four pixels; the core takes
        // the rest of the way down to what it keeps.
        val half = size.first >= KEPT_WIDE * 2 || size.second >= KEPT_TALL * 2
        val width = if (half) size.first / 2 else size.first
        val height = if (half) size.second / 2 else size.second
        val asked = runCatching {
            val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
            PixelCopy.request(from, bitmap, { result ->
                try {
                    if (result == PixelCopy.SUCCESS) {
                        val pixels = ByteArray(bitmap.byteCount)
                        bitmap.copyPixelsToBuffer(ByteBuffer.wrap(pixels))
                        keep(TakenPicture.Pixels(width.toUInt(), height.toUInt(), bitmap.rowBytes.toUInt(), PixelOrder.RGBA, pixels))
                    } else {
                        Log.i("pace", "last picture: the system copied none ($result)")
                    }
                } finally {
                    bitmap.recycle()
                    under.decrementAndGet()
                }
            }, handler)
        }
        asked.onFailure {
            under.decrementAndGet()
            Log.i("pace", "last picture: not copied: ${it.message}")
        }
    }

    /** The app goes away: what is on its way is written, on this object's thread. */
    fun finish(device: Device) = finish(device, 0)

    private fun finish(device: Device, waited: Int) {
        handler.postDelayed({
            if (under.get() > 0 && waited < MOST_WAITS) finish(device, waited + 1) else device.finishLastPictures()
        }, if (under.get() > 0) WAIT_MS else 0L)
    }

    /** The widest and tallest the core keeps (`pace_client::pictures`): what is more than twice that is halved here. */
    private const val KEPT_WIDE = 960
    private const val KEPT_TALL = 1200
    private const val WAIT_MS = 20L
    private const val MOST_WAITS = 25
}
