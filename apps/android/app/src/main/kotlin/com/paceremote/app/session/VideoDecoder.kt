package com.paceremote.app.session

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.content.Context
import android.graphics.SurfaceTexture
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Process
import android.os.SystemClock
import android.util.Log
import android.view.Surface
import com.paceremote.app.Prefs
import com.paceremote.app.mainHandler
import uniffi.pace_client.VideoCodec
import uniffi.pace_client.VideoFrame
import uniffi.pace_client.H264RecoveryProbe
import uniffi.pace_client.h264RecoveryProbes
import uniffi.pace_client.hevc444Probe
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * Decodes the stream with MediaCodec and puts each picture on screen.
 *
 * Frames arrive from the Rust core as MediaCodec takes them: H.264 and
 * HEVC as the host sent them (Annex B), with the parameter sets in front
 * of every keyframe and also apart, to start a decoder with; AV1 as OBUs,
 * with its `av1C` record as the codec-specific data. Each picture is
 * released the moment it is decoded (or, for a preset that favors motion,
 * with its turn on the display's refresh, [Pacing]): straight onto the view's `Surface`
 * (a `SurfaceView`, which the system composes with no copy through the
 * app) when it is shown at one stream pixel on one screen pixel, or when
 * the scaler is linear; onto the [presenter]'s when it is shown at another
 * size, and the presenter draws it at once through the sharp filter.
 * The decoder moves between the two with the picture that comes after the
 * view's [Spot] says the size changed (`setOutputSurface`), so a pinch or
 * a turn neither restarts it nor asks for a keyframe, and until then the
 * path it was on keeps showing the picture there is.
 *
 * A decoder that can change its picture's size in place (adaptive
 * playback) is kept when the host makes the picture smaller or larger
 * for the network, and only a new codec or a new surface starts another.
 * One the computer says is coming gets its decoder ahead ([prepare]),
 * beside the one in use, so the picture does not stop for it.
 *
 * `decode` is called on the core's frame thread; pictures come out on a
 * thread of the decoder's own.
 */
class VideoDecoder {
    /** Called on the main thread when the decoded picture's size changes: (width, height, reduced). */
    var onPictureSize: ((Int, Int, Boolean) -> Unit)? = null

    /** Called when the stream cannot be decoded until the next keyframe. */
    var onKeyframeNeeded: (() -> Unit)? = null

    /** A frame would not decode, and why (`Session.decodeFailed`). */
    var onDecodeFailed: ((String) -> Unit)? = null

    /** Called with each shown frame's capture time: on the decoder's thread, or the presenter's once drawn. */
    var onShown: ((ULong) -> Unit)? = null

    /**
     * Draws the picture through the sharp filter when it is shown at
     * another size and the scaler is sharp: a decoder drawing onto its
     * `input` releases each picture to it, and a picture counts as shown
     * once it has drawn it. Set before the first surface; closed with the
     * decoder.
     */
    @Volatile
    var presenter: Presenter? = null
        set(value) {
            field?.onPresented = null
            field?.onFree = null
            field = value
            value?.onPresented = Presenter.Presented { presented(it) }
            value?.onFree = Runnable { handler.post(flushHeld) }
            value?.frameRate = panelRate
        }

    /**
     * Set by the active picture preset (true for Games): skips [presenter]
     * so `MediaCodec` renders directly to the hardware `SurfaceView`.
     */
    @Volatile
    var preferBilinear: Boolean = false

    /** When each picture is shown: at once, or paced to the refresh. */
    private val pacing = Pacing()

    /** Pictures paced to the display's refresh: for the presets that favor motion (`Session.smoothPresents`). */
    var smooth: Boolean
        get() = pacing.on
        set(value) = pacing.set(value)

    /**
     * Guards the decoder, the surface and what the stream needs next.
     * Never held while waiting for the decoder: `setSurface` takes it on
     * the main thread.
     */
    private val lock = Any()
    private var surface: Surface? = null

    /** Where the view shows the picture on [surface], and whether at another size. */
    @Volatile
    private var spot: Spot? = null

    /** The newest picture went to the presenter, which can draw it again into another surface. */
    @Volatile
    private var fresh = false

    /** One decoder, and the input buffers it has free, by index: filled by its own thread. */
    private class Running(
        val codec: MediaCodec,
        val inputs: LinkedBlockingQueue<Int>,
        /** The largest picture it takes in place; zeros when it takes none but its first size. */
        val most: Pair<Int, Int>,
        /** Whether it was asked to run as fast as it can (`KEY_OPERATING_RATE`). */
        val atFullRate: Boolean,
        /** Its callbacks, which say where it draws now. */
        val output: Output,
    )

    private var running: Running? = null

    /** A decoder started for a stream that is coming, drawing nowhere yet. */
    private class Next(
        val kind: VideoCodec,
        val sets: List<ByteArray>,
        val run: Running,
        private val texture: SurfaceTexture,
        private val nowhere: Surface,
    ) {
        /** Whether it is for a stream of these parameter sets. */
        fun isFor(kind: VideoCodec, sets: List<ByteArray>) =
            kind == this.kind && sets.size == this.sets.size &&
                sets.indices.all { sets[it].contentEquals(this.sets[it]) }

        /** Its decoder draws elsewhere now: the surface it started on goes. */
        fun letGo() {
            nowhere.release()
            texture.release()
        }

        fun close() {
            runCatching { run.codec.stop() }
            runCatching { run.codec.release() }
            letGo()
        }
    }

    private var next: Next? = null

    /** The running decoder's callbacks, for a picture held for the presenter. */
    @Volatile
    private var output: Output? = null
    private val flushHeld = Runnable { output?.flushHeld() }
    private var codecKind: VideoCodec? = null

    /** The stream's parameter sets as last given, to start a decoder again on a new surface. */
    private var sets: List<ByteArray> = emptyList()
    private var waitingForKeyframe = true
    private var lastAsked = 0L

    @Volatile
    private var shownOne = false

    /**
     * Each frame handed to the decoder: its presentation time, capture
     * time, whether the host made it smaller, and when it went in. Read
     * on the decoder's thread when its picture comes out. A ring with a
     * lock of its own, so nothing is made per frame, and a monitor
     * [queue] waits on for a picture to come out.
     */
    @Suppress("PLATFORM_CLASS_MAPPED_TO_KOTLIN")
    private val queued = java.lang.Object()
    private val queuedTime = LongArray(QUEUED_KEPT)
    private val queuedCapture = LongArray(QUEUED_KEPT)
    private val queuedReduced = BooleanArray(QUEUED_KEPT)
    private val queuedAt = LongArray(QUEUED_KEPT)
    private var queuedFirst = 0
    private var queuedCount = 0

    /** The last presentation time given: each one after it is later. */
    private var lastTime = 0L

    /** What the frame whose picture just came out was, on the decoder's thread. */
    private var outCapture = 0L
    private var outReduced = false
    private var outAt = 0L

    private val meter = DecodeMeter()

    /** A new picture size the decoder announced, said with its first picture. */
    @Volatile
    private var newSize: Pair<Int, Int>? = null
    private var announced = 0 to 0

    /** The size of the last picture decoded; zeros before the first. */
    @Volatile
    var size = 0 to 0
        private set

    /** Ahead of everything but sound: each picture waits for it to be shown. */
    private val thread = HandlerThread("pace-decoder", Process.THREAD_PRIORITY_URGENT_DISPLAY).apply { start() }
    private val handler = Handler(thread.looper)

    /**
     * Nothing shows this session's picture (it is open behind another):
     * after its first picture, frames are not decoded, and the next one
     * decoded is a keyframe asked for when it shows again.
     */
    var hidden = false
        set(value) {
            if (field == value) return
            field = value
            // With no surface yet, the one that comes asks for the keyframe.
            val drawable = synchronized(lock) {
                waitingForKeyframe = true
                surface?.isValid == true
            }
            if (!value && drawable) onKeyframeNeeded?.invoke()
        }

    /**
     * The rate the panel is asked to run at, where that is seamless: what
     * the session asks, then what the computer sends
     * (`SessionStats.panelFps`), up and down with it. 0 asks for nothing.
     */
    var frameRate = 0f
        set(value) {
            field = value
            askPanel()
        }

    /**
     * The screen's fastest rate while a finger steers the pointer, 0 while
     * none does: the pointer is drawn on this device at each refresh, so a
     * 60 frame stream on a 120 Hz screen would otherwise move it in steps
     * twice as long (`StreamView.onSteering`).
     */
    var steerRate = 0f
        set(value) {
            if (field == value) return
            field = value
            askPanel()
        }

    /** What the panel is asked for: the faster of the two. */
    private val panelRate get() = maxOf(frameRate, steerRate)

    private fun askPanel() {
        presenter?.frameRate = panelRate
        synchronized(lock) { surface?.let { applyFrameRate(it) } }
    }

    private fun applyFrameRate(surface: Surface) {
        val rate = panelRate
        if (rate <= 0f || Build.VERSION.SDK_INT < Build.VERSION_CODES.R || !surface.isValid) return
        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                surface.setFrameRate(rate, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE, Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS)
            } else {
                surface.setFrameRate(rate, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE)
            }
            Log.i("pace", "panel: asked for $rate fps")
        }.onFailure { Log.w("pace", "panel: the system refused $rate fps: $it") }
    }

    /** The size the host announced, to start the decoder with. */
    fun announce(width: Int, height: Int) {
        synchronized(lock) { announced = width to height }
    }

    /**
     * Where the picture is shown from now on, with `at` saying where in the
     * view and at what size, or nowhere (the view went away). A running
     * decoder keeps running: through the presenter it is drawn into the new
     * surface at once; straight, the decoder draws onto the new surface and
     * a keyframe is asked for, as nothing is on it yet. With no view, the
     * decoder stops and starts again at the next keyframe.
     */
    fun setSurface(to: Surface?, at: Spot?) {
        var askKeyframe = false
        synchronized(lock) {
            if (surface === to && spot === at) return
            surface = to
            spot = at
            to?.let { applyFrameRate(it) }
            val run = running
            val through = run?.output?.via
            when {
                to == null || run == null -> {
                    stop()
                    presenter?.setTarget(null, null)
                    waitingForKeyframe = true
                    askKeyframe = to != null
                }
                through != null -> if (through.setTarget(to, at, now = fresh)) {
                    askKeyframe = !fresh
                } else {
                    // The presenter cannot draw into it: the decoder does.
                    if (redirect(run, to)) {
                        run.output.via = null
                    } else {
                        stop()
                        waitingForKeyframe = true
                    }
                    dropPresenter()
                    askKeyframe = true
                }
                else -> {
                    if (!redirect(run, to)) {
                        stop()
                        waitingForKeyframe = true
                    }
                    askKeyframe = true
                }
            }
            // With no decoder yet the view keeps its layout: the first
            // picture says which path it takes, most often the last one's.
            running?.let { at?.through(it.output.via != null) }
        }
        if (askKeyframe) onKeyframeNeeded?.invoke()
    }

    /** The running decoder draws onto `to` from now on; false when it would not. */
    private fun redirect(run: Running, to: Surface): Boolean =
        runCatching { run.codec.setOutputSurface(to) }
            .onFailure { Log.w("pace", "decode: the decoder would not move to another surface (${it.message}); starting it again") }
            .isSuccess

    /**
     * The presenter could not draw into the view's surface, and the decoder
     * no longer draws onto it: from now on the decoder draws straight onto
     * the view, and the system scales the picture.
     */
    private fun dropPresenter() {
        Log.w("pace", "present: falling back to the system's scaling")
        val gone = presenter ?: return
        presenter = null
        spot?.through(false)
        gone.close()
    }

    /**
     * The surface the decoder draws the whole picture onto now, the view's
     * or the presenter's, for a copy of it; null before the first picture.
     */
    fun picture(): Surface? = synchronized(lock) {
        val run = running?.takeIf { shownOne } ?: return null
        (run.output.via?.input ?: surface)?.takeIf { it.isValid }
    }

    fun reset() {
        synchronized(lock) {
            stop()
            forgetNext()
            sets = emptyList()
            waitingForKeyframe = true
            shownOne = false
        }
    }

    /** Lets go of the decoder, the presenter and the decoder's thread: the session is over. */
    fun close() {
        synchronized(lock) {
            stop()
            forgetNext()
            surface = null
        }
        presenter?.close()
        presenter = null
        // The refresh is no longer listened to.
        pacing.set(false)
        thread.quitSafely()
    }

    private fun stop() {
        running?.codec?.let {
            runCatching { it.stop() }
            runCatching { it.release() }
        }
        running = null
        fresh = false
        // What it held never comes out: the next decoder starts empty.
        synchronized(queued) {
            queuedCount = 0
            queued.notifyAll()
        }
    }

    /**
     * The stream changes soon to one that starts as `start` does, a
     * keyframe of a blank picture: a decoder for it is started now, on a
     * thread of its own, beside the one in use, and takes over at the
     * keyframe that carries the same parameter sets. `ready` is called once
     * it has decoded `start`, when none is needed, and when none could be
     * had (a device may have room for one decoder only): the change then
     * starts one, as a change nobody announced does.
     */
    fun prepare(start: VideoFrame, ready: () -> Unit) {
        val (w, h) = start.width.toInt() to start.height.toInt()
        val needed = synchronized(lock) {
            forgetNext()
            val now = running
            val inPlace = now != null && codecKind == start.codec && w <= now.most.first && h <= now.most.second
            now != null && !inPlace && !(hidden && shownOne)
        }
        if (!needed) return ready()
        Thread({
            val began = SystemClock.elapsedRealtime()
            val made = runCatching { startAhead(start, w, h) }
                .onFailure { Log.i("pace", "decode: no decoder ahead of the change (${it.message})") }
                .getOrNull()
            if (made != null) {
                synchronized(lock) {
                    forgetNext()
                    // The session may have ended meanwhile.
                    if (thread.isAlive) next = made else made.close()
                }
                // A change that never comes keeps no decoder.
                handler.postDelayed({ synchronized(lock) { if (next === made) forgetNext() } }, AHEAD_KEPT_MS)
                Log.i("pace", "decode: a decoder ahead of the change in ${SystemClock.elapsedRealtime() - began} ms")
            }
            ready()
        }, "pace-decoder-ahead").start()
    }

    private fun forgetNext() {
        next?.close()
        next = null
    }

    /** Starts a decoder for the stream `start` begins, drawing nowhere, and has it decode `start`. */
    private fun startAhead(start: VideoFrame, w: Int, h: Int): Next {
        val texture = SurfaceTexture(false)
        val nowhere = Surface(texture)
        try {
            val run = make(start.codec, mime(start.codec), w, h, nowhere, null, !fullRateRefused, start.parameterSets, ahead = true)
            try {
                val index = run.inputs.poll(AHEAD_START_MS, TimeUnit.MILLISECONDS) ?: error("it took nothing")
                run.codec.getInputBuffer(index)!!.apply { clear(); put(start.data) }
                run.codec.queueInputBuffer(index, 0, start.data.size, 0, MediaCodec.BUFFER_FLAG_KEY_FRAME)
                // A decoder that holds its first pictures back is started
                // all the same.
                run.output.warm.await(AHEAD_START_MS, TimeUnit.MILLISECONDS)
                return Next(start.codec, start.parameterSets, run, texture, nowhere)
            } catch (e: Exception) {
                runCatching { run.codec.release() }
                throw e
            }
        } catch (e: Exception) {
            nowhere.release()
            texture.release()
            throw e
        }
    }

    /**
     * The decoder started ahead takes the running one's place, when it is
     * for the stream `frame` begins. Under `lock`.
     */
    private fun adopt(frame: VideoFrame): Boolean {
        val made = next ?: return false
        if (!made.isFor(frame.codec, frame.parameterSets)) return false
        val view = surface ?: return false
        // The last pictures of the old stream are shown first.
        synchronized(queued) { if (queuedCount > 0) queued.wait(LAST_PICTURES_MS) }
        next = null
        stop()
        val through = presenterFor(view)
        if (!redirect(made.run, through?.input ?: view)) {
            made.close()
            return false
        }
        made.letGo()
        made.run.output.adopted(through)
        output = made.run.output
        running = made.run
        Log.i("pace", "decode: the decoder started ahead takes over")
        return true
    }

    /**
     * Decodes one frame. Returns whether the decoder took it: the host may
     * refer back to a frame only once the decoder has it.
     */
    fun decode(frame: VideoFrame): Boolean {
        var needKeyframe = false
        val run = synchronized(lock) {
            // The stream's parameter sets, even while hidden: they come
            // once, with the keyframe that changes them, and the keyframe
            // asked for when it shows again carries none.
            if (frame.parameterSets.isNotEmpty()) {
                val now = running
                val (w, h) = if (frame.width > 0u) frame.width.toInt() to frame.height.toInt() else announced
                if (now != null && codecKind == frame.codec && w <= now.most.first && h <= now.most.second) {
                    // A new size the running decoder takes in place: the
                    // keyframe carries the new parameter sets, and the
                    // picture never goes dark.
                    meter.kept.incrementAndGet()
                } else if (!adopt(frame)) {
                    // A new stream: a decoder for it.
                    stop()
                }
                sets = frame.parameterSets
                codecKind = frame.codec
                waitingForKeyframe = true
            }
            // Hidden, once it has a picture to come back to: a session
            // opened behind another still decodes its first one.
            if (hidden && shownOne) return false
            // Nowhere to draw: the surface that comes asks for a keyframe,
            // and one asked for now would be spent before it is there.
            val surface = surface
            if (surface == null || !surface.isValid) return false
            if (waitingForKeyframe && !frame.keyframe) {
                // Pictures are coming but none can start the decoder: the
                // keyframe asked for may have been dropped, so ask again.
                val now = SystemClock.elapsedRealtime()
                if (now - lastAsked >= 1000) {
                    lastAsked = now
                    needKeyframe = true
                }
                return@synchronized null
            }
            if (sets.isEmpty()) {
                needKeyframe = true
                return@synchronized null
            }
            if (running == null) {
                if (frame.width > 0u) announced = frame.width.toInt() to frame.height.toInt()
                running = start(frame.codec, surface)
                if (running == null) needKeyframe = true
            }
            running
        }
        val took = run != null && queue(frame, run).also { if (!it) needKeyframe = true }
        if (needKeyframe) onKeyframeNeeded?.invoke()
        return took
    }

    /**
     * Hands `frame` to `run`'s decoder; false when it could not, and a
     * keyframe is needed.
     *
     * A decoder that is behind is waited for, however long: every frame
     * after a keyframe needs the one before it. Never more than
     * [IN_DECODER] frames wait inside it, so the rest wait in the core,
     * which measures how far behind the decoder is, has the host send it
     * less, and skips to the present when it falls too far behind
     * (`keeping_up` in pace-client). Only a decoder that has taken nothing
     * and given nothing back for [STUCK_MS] has stopped, and starts over
     * at a keyframe.
     */
    private fun queue(frame: VideoFrame, run: Running): Boolean {
        val index = inputFor(run) ?: return false
        synchronized(lock) {
            // Stopped meanwhile (a new surface): its keyframe is asked for.
            if (running !== run) return false
            val codec = run.codec
            try {
                val buffer = codec.getInputBuffer(index)!!
                buffer.clear()
                if (buffer.remaining() < frame.data.size) {
                    Log.w("pace", "decode: frame ${frame.number} is larger than the decoder's buffer")
                    codec.queueInputBuffer(index, 0, 0, 0, 0)
                    waitingForKeyframe = true
                    return false
                }
                buffer.put(frame.data)
                // A presentation time of the device's own, counting up:
                // the host's clock means nothing to a decoder.
                val at = SystemClock.elapsedRealtimeNanos()
                val time = maxOf(at / 1000, lastTime + 1)
                lastTime = time
                remember(time, frame.captureUs.toLong(), frame.reduced, at)
                val flags = if (frame.keyframe) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                codec.queueInputBuffer(index, 0, buffer.position(), time, flags)
                waitingForKeyframe = false
                return true
            } catch (e: Exception) {
                Log.w("pace", "decode: frame ${frame.number} failed (${e.message}); asking for a keyframe")
                stop()
                waitingForKeyframe = true
                return false
            }
        }
    }

    /**
     * A free input buffer of `run`'s decoder once fewer than [IN_DECODER]
     * frames are inside it, however long that takes; null when it was
     * replaced meanwhile, or has stopped.
     */
    private fun inputFor(run: Running): Int? {
        while (true) {
            if (roomInDecoder(POLL_MS)) run.inputs.poll(POLL_MS, TimeUnit.MILLISECONDS)?.let { return it }
            synchronized(lock) {
                // Stopped meanwhile (a new surface): its keyframe is asked for.
                if (running !== run) return null
                if (SystemClock.elapsedRealtime() - run.output.movedAt >= STUCK_MS) {
                    Log.w("pace", "decode: the decoder took and gave nothing for $STUCK_MS ms; starting it again at a keyframe")
                    stop()
                    waitingForKeyframe = true
                    return null
                }
            }
        }
    }

    /**
     * Whether fewer than [IN_DECODER] frames are inside the decoder, waiting
     * up to `ms` for one to come out.
     */
    private fun roomInDecoder(ms: Long): Boolean = synchronized(queued) {
        if (queuedCount >= IN_DECODER) queued.wait(ms)
        queuedCount < IN_DECODER
    }

    private fun remember(time: Long, capture: Long, reduced: Boolean, at: Long) = synchronized(queued) {
        if (queuedCount == QUEUED_KEPT) {
            queuedFirst = (queuedFirst + 1) % QUEUED_KEPT
            queuedCount--
        }
        val i = (queuedFirst + queuedCount) % QUEUED_KEPT
        queuedTime[i] = time
        queuedCapture[i] = capture
        queuedReduced[i] = reduced
        queuedAt[i] = at
        queuedCount++
    }

    /** Whether the frame of presentation time `time` was one the host made smaller; nothing is forgotten. */
    private fun reducedAt(time: Long): Boolean = synchronized(queued) {
        var reduced = false
        for (n in 0 until queuedCount) {
            val i = (queuedFirst + n) % QUEUED_KEPT
            if (queuedTime[i] > time) break
            reduced = queuedReduced[i]
        }
        reduced
    }

    /** When the frame of presentation time `time` was captured; nothing is forgotten. */
    private fun captureAt(time: Long): Long = synchronized(queued) {
        var capture = 0L
        for (n in 0 until queuedCount) {
            val i = (queuedFirst + n) % QUEUED_KEPT
            if (queuedTime[i] > time) break
            capture = queuedCapture[i]
        }
        capture
    }

    /** The presenter drew the picture of presentation time `time`: it is on screen. */
    private fun presented(time: Long) {
        if (!shownAt(time)) return
        meter.shown(outAt)
        onShown?.invoke(outCapture.toULong())
    }

    /**
     * Finds the frame shown at presentation time `time` (into `out*`);
     * what was queued before it is forgotten. False when none was queued.
     */
    private fun shownAt(time: Long): Boolean = synchronized(queued) {
        var found = false
        while (queuedCount > 0 && queuedTime[queuedFirst] <= time) {
            outCapture = queuedCapture[queuedFirst]
            outReduced = queuedReduced[queuedFirst]
            outAt = queuedAt[queuedFirst]
            found = true
            queuedFirst = (queuedFirst + 1) % QUEUED_KEPT
            queuedCount--
        }
        if (found) queued.notifyAll()
        found
    }

    /**
     * The presenter, when the picture is shown at another size (it draws
     * only from the first picture); else null: straight onto the view,
     * which the presenter lets go of first.
     */
    private fun presenterFor(surface: Surface): Presenter? {
        var through = presenter?.takeIf { !preferBilinear && spot?.place?.scaled == true }
        if (through != null && !through.setTarget(surface, spot, now = false)) {
            dropPresenter()
            through = null
        }
        if (through == null) presenter?.setTarget(null, null)
        spot?.through(through != null)
        return through
    }

    private fun start(kind: VideoCodec, surface: Surface): Running? {
        val through = presenterFor(surface)
        val onto = through?.input ?: surface
        val mime = mime(kind)
        val (w, h) = announced.let { if (it.first > 0) it else 1920 to 1080 }
        // Asked to run as fast as it can, where that has not stopped a
        // decoder on this device before.
        val fullRate = !fullRateRefused
        return try {
            make(kind, mime, w, h, onto, through, fullRate, sets).also { output = it.output }
        } catch (e: Exception) {
            if (fullRate) {
                Log.w("pace", "decode: the decoder refused to run at full rate (${e.message}); starting it without")
                fullRateRefused = true
                runCatching { make(kind, mime, w, h, onto, through, false, sets).also { output = it.output } }.getOrElse {
                    failedToStart(mime, it)
                }
            } else {
                failedToStart(mime, e)
            }
        }
    }

    private fun failedToStart(mime: String, e: Throwable): Running? {
        Log.w("pace", "decode: could not start the decoder for $mime: ${e.message}")
        onDecodeFailed?.invoke("the decoder wouldn't start for this stream")
        return null
    }

    private fun make(
        kind: VideoCodec,
        mime: String,
        w: Int,
        h: Int,
        surface: Surface,
        through: Presenter?,
        fullRate: Boolean,
        sets: List<ByteArray>,
        ahead: Boolean = false,
    ): Running {
        val format = MediaFormat.createVideoFormat(mime, w, h)
        // The parameter sets, as the decoder's own start: SPS and PPS for
        // H.264; VPS, SPS and PPS in one for HEVC.
        fun withStart(sets: List<ByteArray>) = java.nio.ByteBuffer.wrap(sets.flatMap { START_CODE.toList() + it.toList() }.toByteArray())
        if (kind == VideoCodec.AV1) {
            // The `av1C` record, as it is.
            format.setByteBuffer("csd-0", java.nio.ByteBuffer.wrap(sets[0]))
        } else if (kind == VideoCodec.H264 && sets.size >= 2) {
            format.setByteBuffer("csd-0", withStart(sets.take(1)))
            format.setByteBuffer("csd-1", withStart(sets.drop(1)))
        } else {
            format.setByteBuffer("csd-0", withStart(sets))
        }
        // Each picture out as soon as it is in, at the front of the queue.
        if (Build.VERSION.SDK_INT >= 30) format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
        if (fullRate) {
            // As fast as it can go: many decoders otherwise run their
            // clocks for a film's 30 frames a second, and take longer
            // over each picture. Real-time priority is not asked with it:
            // a decoder that cannot meet both has stopped mid-stream on
            // some phones.
            format.setInteger(MediaFormat.KEY_OPERATING_RATE, Short.MAX_VALUE.toInt())
        } else {
            format.setInteger(MediaFormat.KEY_PRIORITY, 0)
        }
        // The same asked of the decoders that have a key of their own for
        // it (a decoder ignores a key it does not know).
        for (key in LOW_LATENCY_KEYS) format.setInteger(key, 1)
        val codec = decoderName(mime)?.let { MediaCodec.createByCodecName(it) } ?: MediaCodec.createDecoderByType(mime)
        try {
            // A decoder that changes its picture's size in place is told
            // the largest it will see: either way round, for a screen made
            // at a device's size that turns with it.
            var most = 0 to 0
            val caps = runCatching { codec.codecInfo.getCapabilitiesForType(mime) }.getOrNull()
            if (caps?.isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_AdaptivePlayback) == true) {
                val side = maxOf(w, h)
                most = if (caps.videoCapabilities?.isSizeSupported(side, side) == true) side to side else w to h
                format.setInteger(MediaFormat.KEY_MAX_WIDTH, most.first)
                format.setInteger(MediaFormat.KEY_MAX_HEIGHT, most.second)
            }
            val free = LinkedBlockingQueue<Int>()
            val callbacks = Output(codec, free, through, ahead)
            codec.setCallback(callbacks, handler)
            codec.configure(format, surface, null, 0)
            codec.start()
            meter.started.incrementAndGet()
            // Whether it shows each picture as it is decoded when asked
            // (`KEY_LOW_LATENCY` above), said for the log: a decoder that
            // does not may hold pictures until later ones come, as
            // Android's software H.264 decoder holds two.
            val lowLatency = Build.VERSION.SDK_INT >= 30 &&
                caps?.isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency) == true
            Log.i(
                "pace",
                "decode: ${codec.name} for $mime, ${w}x$h" +
                    (if (most.first > 0) ", new sizes in place up to ${most.first}x${most.second}" else "") +
                    (if (fullRate) ", at full rate" else "") +
                    (if (lowLatency) ", low latency" else ", no low latency mode"),
            )
            return Running(codec, free, most, fullRate, callbacks)
        } catch (e: Exception) {
            runCatching { codec.release() }
            throw e
        }
    }

    /** What one decoder says: free input buffers, and pictures, shown at once. */
    private inner class Output(
        private val mine: MediaCodec,
        private val free: LinkedBlockingQueue<Int>,
        /** The presenter it draws onto now, or null for the view's own surface: changed under `lock`. */
        @Volatile var via: Presenter?,
        /** It was started for a stream still to come: nothing it gives is shown. */
        @Volatile private var ahead: Boolean,
    ) : MediaCodec.Callback() {
        /** It gave its first picture, or stopped, before its stream came. */
        val warm = CountDownLatch(1)

        /** The size its stream has, said before it was the stream's decoder. */
        @Volatile
        private var aheadSize = 0 to 0

        /** The stream it was started for is here, drawn through `through` or straight. Under `lock`. */
        fun adopted(through: Presenter?) {
            via = through
            movedAt = SystemClock.elapsedRealtime()
            ahead = false
            aheadSize.takeIf { it.first > 0 && it != size }?.let {
                size = it
                newSize = it
            }
        }

        /** Whether a picture of this decoder's has gone to the screen. */
        private var showed = false

        /** The picture size the presenter was last told. */
        private var told = 0 to 0

        /** The newest picture waiting for the presenter to draw the last, or -1. */
        private var held = -1

        /** When that one was captured. */
        private var heldCapture = 0L

        // No lock here: `decode` waits on this queue.
        override fun onInputBufferAvailable(codec: MediaCodec, index: Int) {
            free.offer(index)
            moved()
        }

        /** When the decoder last freed an input buffer or gave a picture back (elapsedRealtime). */
        @Volatile
        var movedAt = SystemClock.elapsedRealtime()

        /** The decoder took or gave something: it has not stopped. */
        private fun moved() {
            movedAt = SystemClock.elapsedRealtime()
        }

        override fun onOutputBufferAvailable(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
            moved()
            if (ahead) {
                runCatching { codec.releaseOutputBuffer(index, false) }
                warm.countDown()
                return
            }
            // A picture is the moment to change path: the one it goes on
            // until then still shows the last picture where it should be.
            if (info.size >= 0 && !route()) return
            val through = via
            if (through != null) {
                presentLater(codec, index, info, through)
                return
            }
            fresh = false
            val known = shownAt(info.presentationTimeUs)
            val shown = pacing.release(codec, index, outCapture)
            // The first picture at a new size says the size, and whether
            // the host made this picture smaller: the frame it came from,
            // not the newest one queued.
            newSize?.let { (w, h) ->
                newSize = null
                val reduced = known && outReduced
                mainHandler.post { onPictureSize?.invoke(w, h, reduced) }
            }
            if (shown && known && info.size >= 0) {
                shownOne = true
                showed = true
                meter.shown(outAt)
                onShown?.invoke(outCapture.toULong())
            }
        }

        /** A picture to the presenter, which says when it is on screen (`presented`). */
        private fun presentLater(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo, through: Presenter) {
            val now = size
            if (now != told && now.first > 0) {
                told = now
                through.sizeFrom(info.presentationTimeUs, now.first, now.second)
            }
            newSize?.let { (w, h) ->
                newSize = null
                val reduced = reducedAt(info.presentationTimeUs)
                mainHandler.post { onPictureSize?.invoke(w, h, reduced) }
            }
            if (info.size < 0) {
                runCatching { codec.releaseOutputBuffer(index, false) }
                return
            }
            val capture = captureAt(info.presentationTimeUs)
            // While the presenter is still drawing the last picture, only
            // the newest waits: an older one would only be drawn over.
            if (!through.free()) {
                if (held >= 0) runCatching { codec.releaseOutputBuffer(held, false) }
                held = index
                heldCapture = capture
                // Should the picture drawing never come back, the held one goes once it is stale.
                handler.removeCallbacks(flushHeld)
                handler.postDelayed(flushHeld, 300)
                return
            }
            give(index, capture, through)
        }

        private fun give(index: Int, captureUs: Long, through: Presenter) {
            through.taken()
            through.presentAtNs = pacing.dueNs(captureUs)
            if (runCatching { mine.releaseOutputBuffer(index, true) }.isSuccess) {
                shownOne = true
                showed = true
                fresh = true
            }
        }

        /**
         * Puts the decoder on the path this picture takes: through the
         * presenter when the view shows it at another size, else straight
         * onto the view's surface. False when the decoder had to stop, and
         * the picture goes nowhere.
         */
        private fun route(): Boolean {
            val now = via
            val want = presenter?.takeIf { !preferBilinear && spot?.place?.scaled == true }
            if (want === now) return true
            synchronized(lock) {
                val run = running
                if (run == null || run.codec !== mine) return false
                val view = surface ?: return true
                val at = spot
                if (want != null) {
                    if (!redirect(run, want.input)) return true
                    want.idle()
                    // Drawn into from the next picture: this one.
                    if (!want.setTarget(view, at, now = false)) {
                        if (!redirect(run, view)) return stopped()
                        dropPresenter()
                        return true
                    }
                    via = want
                    told = 0 to 0
                    Log.i("pace", "present: shown at another size; the picture goes through the sharp filter")
                } else {
                    // The presenter lets go of the view's surface first: a
                    // surface takes one drawer at a time.
                    now?.setTarget(null, null)
                    if (!redirect(run, view)) return stopped()
                    via = null
                    if (held >= 0) runCatching { mine.releaseOutputBuffer(held, false) }
                    held = -1
                    Log.i("pace", "present: one stream pixel on one screen pixel; the picture goes straight to the view")
                }
                at?.through(via != null)
                return true
            }
        }

        /** The decoder would not move: it starts again at the next keyframe. */
        private fun stopped(): Boolean {
            stop()
            waitingForKeyframe = true
            mainHandler.post { onKeyframeNeeded?.invoke() }
            return false
        }

        /** The presenter drew the last picture: the one held for it goes now. */
        fun flushHeld() {
            val through = via ?: return
            if (held < 0 || !through.free()) return
            val index = held
            held = -1
            give(index, heldCapture, through)
        }

        override fun onError(codec: MediaCodec, e: MediaCodec.CodecException) {
            if (ahead) {
                Log.w("pace", "decode: the decoder started ahead stopped (${e.diagnosticInfo})")
                warm.countDown()
                synchronized(lock) { if (next?.run?.codec === mine) forgetNext() }
                return
            }
            Log.w("pace", "decode: the decoder stopped (${e.diagnosticInfo}); asking for a keyframe")
            synchronized(lock) {
                // A decoder already replaced says nothing of this stream.
                val run = running
                if (run == null || run.codec !== mine) return
                // One asked to run at full rate that stops before its first
                // picture is not asked again on this device.
                if (run.atFullRate && !showed) fullRateRefused = true
                onDecodeFailed?.invoke("the decoder stopped: ${e.diagnosticInfo}")
                stop()
                waitingForKeyframe = true
            }
            onKeyframeNeeded?.invoke()
        }

        override fun onOutputFormatChanged(codec: MediaCodec, format: MediaFormat) {
            // The picture's own size: the coded size less its cropping.
            var w = format.getInteger(MediaFormat.KEY_WIDTH)
            var h = format.getInteger(MediaFormat.KEY_HEIGHT)
            if (format.containsKey("crop-right") && format.containsKey("crop-left")) {
                w = format.getInteger("crop-right") - format.getInteger("crop-left") + 1
            }
            if (format.containsKey("crop-bottom") && format.containsKey("crop-top")) {
                h = format.getInteger("crop-bottom") - format.getInteger("crop-top") + 1
            }
            if (ahead) {
                aheadSize = w to h
                return
            }
            if (w <= 0 || h <= 0 || size == w to h) return
            size = w to h
            newSize = w to h
        }
    }

    companion object {
        private val START_CODE = byteArrayOf(0, 0, 0, 1)

        /** Frames remembered in `queued`: more than any decoder holds. */
        private const val QUEUED_KEPT = 64

        /**
         * Frames inside the decoder at most: more than one that holds two
         * until later ones come needs, and few enough that a slow decoder
         * holds no more than a moment of the picture.
         */
        private const val IN_DECODER = 4

        /** How often a wait for the decoder looks whether it was replaced. */
        private const val POLL_MS = 100L

        /** How long a decoder started ahead may take to take its first frame, and to give it back. */
        private const val AHEAD_START_MS = 600L

        /** How long one is kept for a change that does not come. */
        private const val AHEAD_KEPT_MS = 10_000L

        /** How long the old stream's last pictures are waited for at a change. */
        private const val LAST_PICTURES_MS = 30L

        /** A decoder that took and gave nothing this long has stopped. */
        private const val STUCK_MS = 3000L

        /**
         * A decoder here refused to run at full rate, or stopped before
         * its first picture when asked to: not asked again until the app
         * starts over.
         */
        @Volatile
        private var fullRateRefused = false

        /** Vendors' own keys for "show each picture as it is decoded": Qualcomm's, HiSilicon's, Samsung's, Amlogic's and MediaTek's. */
        private val LOW_LATENCY_KEYS = listOf(
            "vendor.qti-ext-dec-low-latency.enable",
            "vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-req",
            "vendor.rtc-ext-dec-low-latency.enable",
            "vendor.low-latency.enable",
            "vdec-lowlatency",
        )

        private fun mime(kind: VideoCodec) = when (kind) {
            VideoCodec.H264 -> MediaFormat.MIMETYPE_VIDEO_AVC
            VideoCodec.HEVC -> MediaFormat.MIMETYPE_VIDEO_HEVC
            VideoCodec.AV1 -> MIME_AV1
        }

        /** `MediaFormat.MIMETYPE_VIDEO_AV1`, which needs API 29 to name. */
        private const val MIME_AV1 = "video/av01"

        /** Whether a decoder for `mime` runs in this device's hardware. */
        private fun inHardware(mime: String): Boolean = runCatching {
            MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.any { info ->
                !info.isEncoder && info.supportedTypes.any { it.equals(mime, true) } && hardware(info)
            }
        }.getOrDefault(false)

        /** Whether any decoder here, hardware or software, takes `mime`. */
        private fun decodes(mime: String): Boolean = runCatching {
            MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.any { info ->
                !info.isEncoder && info.supportedTypes.any { it.equals(mime, true) }
            }
        }.getOrDefault(false)

        /** Whether a hardware decoder here takes HEVC 4:4:4; null until known. */
        @Volatile
        private var hevc444: Boolean? = null

        /** What this device also decodes in 4:4:4: HEVC, where hardware decoded the probe frame. */
        fun offered444(): List<VideoCodec> =
            if (hevc444 == true && VideoCodec.HEVC in supportedCodecs()) listOf(VideoCodec.HEVC) else emptyList()

        /**
         * Learns whether the hardware decodes HEVC 4:4:4, once per system
         * build, off the main thread: Android lists no such profile, so
         * one frame is decoded. Until it is known, sessions offer 4:2:0.
         */
        fun probe444(context: Context) {
            val prefs = Prefs.of(context)
            val key = "video.hevc444.${Build.FINGERPRINT}"
            if (prefs.contains(key)) {
                hevc444 = prefs.getBoolean(key, false)
                return
            }
            Thread({
                val result = runCatching { decodesProbe() }.getOrDefault(false)
                hevc444 = result
                prefs.edit().putBoolean(key, result).apply()
                Log.i("pace", "decode: HEVC 4:4:4 in hardware: $result")
            }, "pace-444-probe").start()
        }

        private fun decodesProbe(): Boolean {
            val probe = hevc444Probe()
            val start = byteArrayOf(0, 0, 0, 1)
            val csd = probe.parameterSets.fold(ByteArray(0)) { all, set -> all + start + set }
            // Lengths to start codes, as `decode` does.
            val frame = probe.data.copyOf()
            var at = 0
            while (at + 4 <= frame.size) {
                val length = ((frame[at].toInt() and 255) shl 24) or ((frame[at + 1].toInt() and 255) shl 16) or
                    ((frame[at + 2].toInt() and 255) shl 8) or (frame[at + 3].toInt() and 255)
                frame[at] = 0
                frame[at + 1] = 0
                frame[at + 2] = 0
                frame[at + 3] = 1
                at += 4 + length
            }
            val infos = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.filter {
                // `hardware` leaves out the emulator's own, which can take it down.
                !it.isEncoder && MediaFormat.MIMETYPE_VIDEO_HEVC in it.supportedTypes && hardware(it)
            }
            return infos.any { info ->
                runCatching {
                    val codec = MediaCodec.createByCodecName(info.name)
                    try {
                        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_HEVC, probe.width.toInt(), probe.height.toInt())
                        format.setByteBuffer("csd-0", java.nio.ByteBuffer.wrap(csd))
                        codec.configure(format, null, null, 0)
                        codec.start()
                        val input = codec.dequeueInputBuffer(500_000)
                        if (input < 0) return@runCatching false
                        codec.getInputBuffer(input)!!.put(frame)
                        codec.queueInputBuffer(input, 0, frame.size, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                        val done = MediaCodec.BufferInfo()
                        repeat(20) {
                            val out = codec.dequeueOutputBuffer(done, 50_000)
                            if (out >= 0) {
                                val got = done.size > 0
                                codec.releaseOutputBuffer(out, false)
                                if (got) return@runCatching true
                            }
                        }
                        false
                    } finally {
                        runCatching { codec.stop() }
                        codec.release()
                    }
                }.getOrDefault(false)
            }
        }

        /**
         * Whether the H.264 decoder a session uses takes a recovery frame,
         * one that refers back past frames this device lost, so the
         * stream's `frame_num` skips them; null until known, and offered
         * as false meanwhile, which costs a keyframe for a lost H.264 frame.
         */
        @Volatile
        private var h264Recovery: Boolean? = null

        /** What a session tells the computer (`ConnectOptions.h264Recovery`). */
        fun takesH264Recovery(): Boolean = h264Recovery == true

        /**
         * Learns whether the H.264 decoder takes a recovery frame, once per
         * system build, off the main thread: each probe stream, as a device
         * that lost 14 frames gets it, must end in the pictures the core
         * names. Real decoders differ; only decoding one tells.
         */
        fun probeH264Recovery(context: Context) {
            val prefs = Prefs.of(context)
            Thread({
                val probes = h264RecoveryProbes()
                val tag = probes.mapNotNull { it.pictures.firstOrNull()?.toString(16) }.joinToString(".")
                val key = "video.h264recovery.$tag.${Build.FINGERPRINT}"
                if (prefs.contains(key)) {
                    h264Recovery = prefs.getBoolean(key, false)
                    return@Thread
                }
                val result = probes.isNotEmpty() && probes.all { probe ->
                    runCatching { decodesRecovery(probe) }.getOrDefault(false)
                }
                h264Recovery = result
                prefs.edit().putBoolean(key, result).apply()
                Log.i("pace", "decode: H.264 recovery frames: $result")
            }, "pace-h264-recovery-probe").start()
        }

        private fun decodesRecovery(probe: H264RecoveryProbe): Boolean {
            val mime = MediaFormat.MIMETYPE_VIDEO_AVC
            val start = byteArrayOf(0, 0, 0, 1)
            val codec = decoderName(mime)?.let { MediaCodec.createByCodecName(it) } ?: MediaCodec.createDecoderByType(mime)
            try {
                val format = MediaFormat.createVideoFormat(mime, probe.width.toInt(), probe.height.toInt())
                format.setByteBuffer("csd-0", java.nio.ByteBuffer.wrap(start + probe.parameterSets[0]))
                format.setByteBuffer("csd-1", java.nio.ByteBuffer.wrap(start + probe.parameterSets[1]))
                format.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible)
                codec.configure(format, null, null, 0)
                codec.start()
                val last = ArrayList<ULong>()
                val done = MediaCodec.BufferInfo()
                var ended = false
                // One picture out, if one is ready within `waitUs`.
                fun drain(waitUs: Long): Boolean {
                    val out = codec.dequeueOutputBuffer(done, waitUs)
                    if (out < 0) return false
                    if (done.size > 0) codec.getOutputImage(out)?.use { image -> digest(image)?.let(last::add) }
                    codec.releaseOutputBuffer(out, false)
                    ended = done.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0
                    return !ended
                }
                for ((i, frame) in probe.frames.withIndex()) {
                    // Lengths to start codes, as `decode` does.
                    val data = frame.copyOf()
                    var at = 0
                    while (at + 4 <= data.size) {
                        val length = ((data[at].toInt() and 255) shl 24) or ((data[at + 1].toInt() and 255) shl 16) or
                            ((data[at + 2].toInt() and 255) shl 8) or (data[at + 3].toInt() and 255)
                        start.copyInto(data, at)
                        at += 4 + length
                    }
                    val input = codec.dequeueInputBuffer(500_000)
                    if (input < 0) return false
                    codec.getInputBuffer(input)!!.put(data)
                    val end = if (i == probe.frames.size - 1) MediaCodec.BUFFER_FLAG_END_OF_STREAM else 0
                    codec.queueInputBuffer(input, 0, data.size, i * 33_333L, end)
                    while (drain(10_000)) { }
                }
                // What it held back, up to the end of the stream.
                var waits = 0
                while (!ended && waits++ < 50) drain(20_000)
                return last.takeLast(probe.pictures.size) == probe.pictures
            } finally {
                runCatching { codec.stop() }
                codec.release()
            }
        }

        /**
         * A 4:2:0 picture's samples run through FNV-1a, 64-bit: every luma
         * sample row by row, then every Cb, then every Cr, as the core's
         * `RECOVERY_PROBE_PICTURES` are, whatever the decoder's layout.
         */
        private fun digest(image: android.media.Image): ULong? {
            if (image.format != android.graphics.ImageFormat.YUV_420_888) return null
            var digest = 0xcbf29ce484222325uL
            val crop = image.cropRect
            for ((i, plane) in image.planes.withIndex()) {
                val sub = if (i == 0) 1 else 2
                val buffer = plane.buffer
                for (y in 0 until crop.height() / sub) {
                    for (x in 0 until crop.width() / sub) {
                        val at = (crop.top / sub + y) * plane.rowStride + (crop.left / sub + x) * plane.pixelStride
                        digest = (digest xor (buffer.get(at).toULong() and 0xffuL)) * 0x100000001b3uL
                    }
                }
            }
            return digest
        }

        /** Of what this device decodes, what its hardware decodes. */
        fun hardwareCodecs(): List<VideoCodec> = supportedCodecs().filter { inHardware(mime(it)) }

        /**
         * The codec Settings asks for, when this device decodes it. A session
         * offers everything this device decodes and asks for this one apart,
         * so a computer that cannot send it still sends a picture, and says
         * why.
         */
        fun askedCodec(wanted: VideoCodec?): VideoCodec? = wanted?.takeIf { it in supportedCodecs() }

        /**
         * What this device decodes, best first: AV1 and HEVC where its
         * hardware decodes them (in software they cost more than they
         * save), then H.264, which every Android device decodes. AV1 that
         * only Android's software decoder (dav1d) takes comes last: a host
         * sends it only when it has nothing else in common, or when it is
         * the codec chosen in Settings.
         */
        fun supportedCodecs(): List<VideoCodec> {
            val hardwareHevc = inHardware(MediaFormat.MIMETYPE_VIDEO_HEVC)
            val hardwareAv1 = inHardware(MIME_AV1)
            // With no hardware decoder at all (an emulator), HEVC first as
            // well: Android's software H.264 decoder shows a picture only
            // once two more have come, whatever the stream says of its
            // order (it has no low latency mode), and its software HEVC
            // decoder shows each as it is decoded.
            val softwareOnly = runCatching {
                MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.none { info ->
                    !info.isEncoder && info.supportedTypes.any { it.equals(MediaFormat.MIMETYPE_VIDEO_AVC, true) } && hardware(info)
                }
            }.getOrDefault(false)
            return buildList {
                if (hardwareAv1) add(VideoCodec.AV1)
                if (hardwareHevc || softwareOnly) add(VideoCodec.HEVC)
                add(VideoCodec.H264)
                if (!hardwareAv1 && decodes(MIME_AV1)) add(VideoCodec.AV1)
            }
        }

        /**
         * The emulator's own decoders ("goldfish") decode on the machine
         * the emulator runs on, and on some machines take the emulator
         * down with them: there the picture is decoded in software. A
         * real device has none of them, and nothing changes.
         */
        private fun emulators(info: MediaCodecInfo) = info.name.contains("goldfish", ignoreCase = true)

        /** The decoder to use for `mime`, when it is not the system's first choice. */
        private fun decoderName(mime: String): String? = runCatching {
            val all = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos
                .filter { info -> !info.isEncoder && info.supportedTypes.any { it.equals(mime, true) } }
            if (all.none(::emulators)) null else all.firstOrNull { !emulators(it) }?.name
        }.getOrNull()

        private fun hardware(info: MediaCodecInfo): Boolean = !emulators(info) && if (Build.VERSION.SDK_INT >= 29) {
            info.isHardwareAccelerated
        } else {
            !info.name.startsWith("OMX.google.") && !info.name.startsWith("c2.android.")
        }
    }
}
