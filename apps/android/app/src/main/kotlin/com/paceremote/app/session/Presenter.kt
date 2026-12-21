package com.paceremote.app.session

import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.EGLContext
import android.opengl.EGLDisplay
import android.opengl.EGLExt
import android.opengl.EGLSurface
import android.opengl.GLES11Ext
import android.opengl.GLES30
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Process
import android.os.SystemClock
import android.util.Log
import android.view.Surface
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * How the picture is resampled when it is shown at another size than the
 * stream's (docs/architecture.md, "The Picture at Another Size"). `SHARP`
 * draws it through [Presenter]; `LINEAR` puts the decoder straight onto
 * the view, and the system composes it with bilinear filtering, as before.
 * A debug build is told `--es PaceScaler linear` for pictures to compare.
 */
enum class Scaler {
    SHARP,
    LINEAR,
    ;

    companion object {
        /** The choice for sessions from now on. */
        @Volatile
        var chosen = SHARP
    }
}

/**
 * Where a view shows the picture: its surface's size and the picture's
 * rectangle in it, in the view's pixels, with the ground around it, and
 * whether that is another size than the stream's. The view sets it on the
 * main thread; the decoder and the presenter read it on their own.
 */
class Spot(private val ground: Int) {
    internal class Place(
        val width: Int,
        val height: Int,
        val left: Float,
        val top: Float,
        val right: Float,
        val bottom: Float,
        val ground: Int,
        /** The picture is shown larger or smaller than the stream: it goes through the presenter. */
        val scaled: Boolean,
    )

    @Volatile
    internal var place = Place(0, 0, 0f, 0f, 0f, 0f, ground, false)
        private set

    /** The presenter drawing into this view's surface now, which draws again when the place moves. */
    @Volatile
    internal var presenter: Presenter? = null

    /**
     * Told on the main thread whether the picture goes through the
     * presenter (true: the view's surface covers the view) or straight from
     * the decoder (false: the surface is laid out on the picture).
     */
    var onThrough: ((Boolean) -> Unit)? = null

    fun set(width: Int, height: Int, picture: RectF, scaled: Boolean) {
        val now = place
        if (now.width == width && now.height == height && now.left == picture.left && now.top == picture.top &&
            now.right == picture.right && now.bottom == picture.bottom && now.scaled == scaled
        ) {
            return
        }
        place = Place(width, height, picture.left, picture.top, picture.right, picture.bottom, ground, scaled)
        presenter?.redraw(this)
    }

    /** The view's surface took this size: the presenter draws again at it. */
    fun resized(width: Int, height: Int) {
        surface = width to height
        presenter?.redraw(this)
    }

    /** The surface's size as the system last said it; zeros before it did. */
    @Volatile
    internal var surface = 0 to 0
        private set

    internal fun through(on: Boolean) {
        com.paceremote.app.mainHandler.post { onThrough?.invoke(on) }
    }
}

/**
 * Draws the decoded picture through the sharp filter at the size it is
 * shown, into a view's surface, on the GPU.
 *
 * Only while the picture is shown at another size than the stream's: at one
 * stream pixel on one screen pixel the decoder draws straight onto the
 * view's surface, and this presenter lets go of it (`VideoDecoder`).
 *
 * The decoder draws onto [input], a `SurfaceTexture` of this presenter's
 * own; each picture is drawn the moment it comes, at once, into the
 * target's surface, which is the whole view (a `SurfaceView`, a tile's
 * `TextureView`, the external display's view), so the system composes
 * it one to one and resamples nothing. Nothing waits for a later picture:
 * a picture that came while the last was being drawn replaces it, and the
 * target is in the system's async mode (swap interval 0), so a picture
 * is never queued behind another.
 *
 * At one stream pixel on one screen pixel (rule 5) each pixel is copied
 * as it is, from the center of its own texel, with no filter.
 *
 * Every GL call is on this presenter's own thread.
 */
class Presenter private constructor() {
    private val thread = HandlerThread("pace-present", Process.THREAD_PRIORITY_URGENT_DISPLAY).apply { start() }
    private val handler = Handler(thread.looper)

    private var display: EGLDisplay = EGL14.EGL_NO_DISPLAY
    private var context: EGLContext = EGL14.EGL_NO_CONTEXT
    private var config: EGLConfig? = null
    private var idle: EGLSurface = EGL14.EGL_NO_SURFACE
    private var texture = 0
    private var program = 0
    private lateinit var frames: SurfaceTexture

    /** What the decoder draws onto. */
    lateinit var input: Surface
        private set

    /** The view's surface drawn into, and its EGL surface: on this thread only. */
    private var target: Surface? = null
    private var window: EGLSurface = EGL14.EGL_NO_SURFACE
    private var spot: Spot? = null

    /** Told each picture drawn, by its presentation time in microseconds (no boxing per frame). */
    fun interface Presented {
        fun presented(timeUs: Long)
    }

    @Volatile
    var onPresented: Presented? = null

    /**
     * Since when a picture given to [input] has not been drawn yet (0 when
     * none): the decoder gives the next only once it is, and keeps only its
     * newest picture meanwhile, so a GPU slower than the stream never builds
     * a queue behind the decoder.
     */
    private val busySince = java.util.concurrent.atomic.AtomicLong(0)

    /** Told when the presenter can take the next picture (on this thread). */
    @Volatile
    var onFree: Runnable? = null

    /** Whether the next picture may be given now. */
    fun free(): Boolean {
        val since = busySince.get()
        // A picture that never came (its decoder was stopped) holds nothing up for long.
        return since == 0L || SystemClock.elapsedRealtimeNanos() - since > STALE_NS
    }

    /** The decoder gave a picture: the next waits until it is drawn. */
    fun taken() = busySince.set(SystemClock.elapsedRealtimeNanos())

    /** The decoder comes back to draw onto [input]: nothing it gave before is waited for. */
    fun idle() = busySince.set(0)

    /** Pictures the decoder put on [input] that this thread has not taken yet. */
    private var pending = 0
    private var drawQueued = false
    private var redrawQueued = false

    /** Whether a picture has been taken: until then the ground is drawn. */
    private var hasPicture = false

    /** The picture's size in stream pixels, and from which presentation time it holds; the one before it. */
    private val sizes = LongArray(6)

    private val matrix = FloatArray(16)
    private val surfaceSize = IntArray(2)

    /** The panel rate asked for (`VideoDecoder.frameRate`), set on each target. */
    @Volatile
    var frameRate = 0f
        set(value) {
            field = value
            handler.post { target?.let { applyFrameRate(it) } }
        }

    // Uniforms.
    private var uSize = 0
    private var uRect = 0
    private var uHeight = 0
    private var uExact = 0
    private var uGround = 0
    private var uOrigin = 0
    private var uStepX = 0
    private var uStepY = 0

    // GPU time per draw, where the driver has timer queries.
    private var timer = false
    private val queries = IntArray(QUERIES)
    private var queryNext = 0
    private val queryBusy = BooleanArray(QUERIES)
    private val gpuNs = LongArray(SAMPLES)
    private val lagNs = LongArray(SAMPLES)
    private var gpuCount = 0
    private var lagCount = 0
    private var drawn = 0
    private var since = 0L
    private var lastScale = 1f
    private val result = IntArray(1)

    /** When the first picture of those pending came, for how long it waited to be drawn. */
    private var pendingSince = 0L

    private fun setUp() {
        display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
        check(display != EGL14.EGL_NO_DISPLAY) { "no EGL display" }
        val version = IntArray(2)
        check(EGL14.eglInitialize(display, version, 0, version, 1)) { "eglInitialize failed" }
        val attributes = intArrayOf(
            EGL14.EGL_RED_SIZE, 8, EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8, EGL14.EGL_ALPHA_SIZE, 8,
            EGL14.EGL_RENDERABLE_TYPE, EGLExt.EGL_OPENGL_ES3_BIT_KHR,
            EGL14.EGL_SURFACE_TYPE, EGL14.EGL_WINDOW_BIT or EGL14.EGL_PBUFFER_BIT,
            EGL14.EGL_NONE,
        )
        val configs = arrayOfNulls<EGLConfig>(1)
        val count = IntArray(1)
        check(EGL14.eglChooseConfig(display, attributes, 0, configs, 0, 1, count, 0) && count[0] > 0) { "no ES 3 config" }
        config = configs[0]
        context = EGL14.eglCreateContext(display, config, EGL14.EGL_NO_CONTEXT, intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 3, EGL14.EGL_NONE), 0)
        check(context != EGL14.EGL_NO_CONTEXT) { "no ES 3 context" }
        idle = EGL14.eglCreatePbufferSurface(display, config, intArrayOf(EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE), 0)
        check(EGL14.eglMakeCurrent(display, idle, idle, context)) { "eglMakeCurrent failed" }

        val names = IntArray(1)
        GLES30.glGenTextures(1, names, 0)
        texture = names[0]
        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, texture)
        // Linear, and read only at texel centers: a 4:2:0 picture's
        // chroma comes filtered by the sampler, its luma exact.
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_MIN_FILTER, GLES30.GL_LINEAR)
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_MAG_FILTER, GLES30.GL_LINEAR)
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_WRAP_S, GLES30.GL_CLAMP_TO_EDGE)
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_WRAP_T, GLES30.GL_CLAMP_TO_EDGE)

        program = link(VERTEX, FRAGMENT)
        GLES30.glUseProgram(program)
        GLES30.glUniform1i(GLES30.glGetUniformLocation(program, "uSource"), 0)
        uSize = GLES30.glGetUniformLocation(program, "uSize")
        uRect = GLES30.glGetUniformLocation(program, "uRect")
        uHeight = GLES30.glGetUniformLocation(program, "uHeight")
        uExact = GLES30.glGetUniformLocation(program, "uExact")
        uGround = GLES30.glGetUniformLocation(program, "uGround")
        uOrigin = GLES30.glGetUniformLocation(program, "uOrigin")
        uStepX = GLES30.glGetUniformLocation(program, "uStepX")
        uStepY = GLES30.glGetUniformLocation(program, "uStepY")
        // One triangle over the whole target: the shader draws the ground
        // around the picture itself.
        val vao = IntArray(1)
        GLES30.glGenVertexArrays(1, vao, 0)
        GLES30.glBindVertexArray(vao[0])

        timer = GLES30.glGetString(GLES30.GL_EXTENSIONS)?.contains("GL_EXT_disjoint_timer_query") == true
        if (timer) GLES30.glGenQueries(QUERIES, queries, 0)

        frames = SurfaceTexture(texture)
        frames.setOnFrameAvailableListener({ arrived() }, handler)
        input = Surface(frames)
        Log.i(
            "pace",
            "present: sharp scaler on ${GLES30.glGetString(GLES30.GL_RENDERER)}" +
                (if (timer) ", GPU time measured" else ", no GPU timer"),
        )
    }

    private fun link(vertex: String, fragment: String): Int {
        fun compile(kind: Int, source: String): Int {
            val shader = GLES30.glCreateShader(kind)
            GLES30.glShaderSource(shader, source)
            GLES30.glCompileShader(shader)
            val ok = IntArray(1)
            GLES30.glGetShaderiv(shader, GLES30.GL_COMPILE_STATUS, ok, 0)
            check(ok[0] != 0) { "shader: ${GLES30.glGetShaderInfoLog(shader)}" }
            return shader
        }
        val p = GLES30.glCreateProgram()
        GLES30.glAttachShader(p, compile(GLES30.GL_VERTEX_SHADER, vertex))
        GLES30.glAttachShader(p, compile(GLES30.GL_FRAGMENT_SHADER, fragment))
        GLES30.glLinkProgram(p)
        val ok = IntArray(1)
        GLES30.glGetProgramiv(p, GLES30.GL_LINK_STATUS, ok, 0)
        check(ok[0] != 0) { "program: ${GLES30.glGetProgramInfoLog(p)}" }
        return p
    }

    /**
     * Draws into `surface` from now on, with the picture where `spot`
     * says, or into nothing; with the picture there is at once when `now`,
     * or only from the next. Returns once done, so a view may let its
     * surface go straight after, and the decoder draw onto one this let
     * go of; false when the surface could not be drawn into, and the
     * decoder should draw onto it itself.
     */
    fun setTarget(surface: Surface?, spot: Spot?, now: Boolean = true): Boolean {
        var ok = true
        val done = CountDownLatch(1)
        handler.post {
            try {
                ok = attach(surface, spot, now)
            } finally {
                done.countDown()
            }
        }
        if (!done.await(2, TimeUnit.SECONDS)) {
            Log.w("pace", "present: the presenter took too long to change its target")
            return false
        }
        return ok
    }

    private fun attach(surface: Surface?, to: Spot?, now: Boolean): Boolean {
        if (surface === target && to === spot) return window != EGL14.EGL_NO_SURFACE || surface == null
        detach()
        if (surface == null || !surface.isValid || to == null) return surface == null
        val made = EGL14.eglCreateWindowSurface(display, config, surface, intArrayOf(EGL14.EGL_NONE), 0)
        if (made == null || made == EGL14.EGL_NO_SURFACE) {
            Log.w("pace", "present: no EGL surface for the view (0x${Integer.toHexString(EGL14.eglGetError())})")
            return false
        }
        window = made
        target = surface
        spot = to
        to.presenter = this
        EGL14.eglMakeCurrent(display, window, window, context)
        // The system's async mode: a picture drawn replaces one not yet
        // shown, and drawing never waits for the panel.
        EGL14.eglSwapInterval(display, 0)
        applyFrameRate(surface)
        if (now) draw(false)
        return true
    }

    private fun detach() {
        spot?.let { if (it.presenter === this) it.presenter = null }
        spot = null
        target = null
        // The log's next period starts when it draws again.
        since = 0L
        drawn = 0
        lagCount = 0
        if (window != EGL14.EGL_NO_SURFACE) {
            EGL14.eglMakeCurrent(display, idle, idle, context)
            EGL14.eglDestroySurface(display, window)
            window = EGL14.EGL_NO_SURFACE
        }
    }

    private fun applyFrameRate(surface: Surface) {
        val rate = frameRate
        if (rate <= 0f || Build.VERSION.SDK_INT < Build.VERSION_CODES.R || !surface.isValid) return
        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                surface.setFrameRate(rate, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE, Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS)
            } else {
                surface.setFrameRate(rate, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE)
            }
        }
    }

    /**
     * The decoded picture is `width` by `height` from presentation time
     * `timeUs` on: told by the decoder with the first picture at a size.
     */
    fun sizeFrom(timeUs: Long, width: Int, height: Int) = synchronized(sizes) {
        sizes[3] = sizes[0]
        sizes[4] = sizes[1]
        sizes[5] = sizes[2]
        sizes[0] = timeUs
        sizes[1] = width.toLong()
        sizes[2] = height.toLong()
    }

    /** On this thread: a picture came. Pictures that came meanwhile are taken with it, and one is drawn. */
    private fun arrived() {
        if (pending == 0) pendingSince = SystemClock.elapsedRealtimeNanos()
        pending++
        if (drawQueued) return
        drawQueued = true
        // After any other arrival already in the queue, so they are drawn as one.
        handler.post(drawNew)
    }

    /**
     * When the picture handed over last is due on the glass
     * (`System.nanoTime()`), or 0 for at once: set by the decoder just
     * before it releases the picture here ([Pacing]).
     */
    @Volatile
    var presentAtNs = 0L

    private val drawNew = Runnable {
        drawQueued = false
        val count = pending
        pending = 0
        repeat(count) { runCatching { frames.updateTexImage() } }
        hasPicture = true
        draw(true)
        busySince.set(0)
        onFree?.run()
    }

    /** The view moved the picture: drawn again, with the picture there is. */
    internal fun redraw(from: Spot) {
        if (redrawQueued) return
        redrawQueued = true
        handler.post {
            redrawQueued = false
            if (from !== spot || drawQueued) return@post
            draw(false)
            // A buffer taken before the surface changed its size is still of
            // the old one, and the system throws it away: on a still screen
            // the picture would stay black. The next is of the new size.
            var again = 0
            while (again++ < BUFFERS && !atSize(from)) draw(false)
        }
    }

    /** Whether what was drawn last was of the size `spot`'s surface has. */
    private fun atSize(spot: Spot): Boolean {
        val (width, height) = spot.surface
        return width <= 0 || window == EGL14.EGL_NO_SURFACE || (surfaceSize[0] == width && surfaceSize[1] == height)
    }

    private fun draw(fresh: Boolean) {
        val place = spot?.place
        if (window == EGL14.EGL_NO_SURFACE || place == null) return
        // The surface's own size: a view just resized may not have it yet,
        // and the system then stretches this one drawing to the view.
        val size = surfaceSize
        EGL14.eglQuerySurface(display, window, EGL14.EGL_WIDTH, size, 0)
        EGL14.eglQuerySurface(display, window, EGL14.EGL_HEIGHT, size, 1)
        val sw = size[0]
        val sh = size[1]
        if (sw <= 0 || sh <= 0 || place.width <= 0 || place.height <= 0) return
        GLES30.glViewport(0, 0, sw, sh)
        val fx = sw.toFloat() / place.width
        val fy = sh.toFloat() / place.height
        var left = place.left * fx
        var top = place.top * fy
        var w = (place.right - place.left) * fx
        var h = (place.bottom - place.top) * fy
        val stamp = frames.timestamp / 1000
        val packed = sizeAt(stamp)
        val pw = (packed ushr 32).toInt()
        val ph = packed.toInt()
        var exact = false
        if (hasPicture && pw > 0 && ph > 0 && w > 0 && h > 0) {
            // One stream pixel on one screen pixel: copied as it is, at a
            // whole pixel's place.
            if (abs(w - pw) < 0.5f && abs(h - ph) < 0.5f) {
                exact = true
                left = left.roundToInt().toFloat()
                top = top.roundToInt().toFloat()
                w = pw.toFloat()
                h = ph.toFloat()
            }
            frames.getTransformMatrix(matrix)
            mapTexels(pw, ph)
            GLES30.glUniform2f(uSize, pw.toFloat(), ph.toFloat())
            GLES30.glUniform4f(uRect, left, top, w, h)
        } else {
            // No picture yet: only the ground.
            GLES30.glUniform2f(uSize, 1f, 1f)
            GLES30.glUniform4f(uRect, 0f, 0f, 0f, 0f)
        }
        GLES30.glUniform1f(uHeight, sh.toFloat())
        GLES30.glUniform1i(uExact, if (exact) 1 else 0)
        val g = place.ground
        GLES30.glUniform3f(uGround, (g shr 16 and 255) / 255f, (g shr 8 and 255) / 255f, (g and 255) / 255f)
        GLES30.glActiveTexture(GLES30.GL_TEXTURE0)
        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, texture)
        val query = if (timer && fresh) beginQuery() else -1
        GLES30.glDrawArrays(GLES30.GL_TRIANGLES, 0, 3)
        if (query >= 0) GLES30.glEndQuery(TIME_ELAPSED)
        val at = presentAtNs
        if (fresh && at > System.nanoTime()) EGLExt.eglPresentationTimeANDROID(display, window, at)
        if (!EGL14.eglSwapBuffers(display, window)) {
            Log.w("pace", "present: swap failed (0x${Integer.toHexString(EGL14.eglGetError())})")
            return
        }
        if (fresh) {
            onPresented?.presented(stamp)
            measure(if (pw > 0) w / pw else 1f)
        }
    }

    /** The size of the picture shown at presentation time `stamp`: width in the high half, height in the low. */
    private fun sizeAt(stamp: Long): Long = synchronized(sizes) {
        val i = if (stamp >= sizes[0] || sizes[4] == 0L) 1 else 4
        (sizes[i] shl 32) or sizes[i + 1]
    }

    /**
     * Sets where each stream pixel's center is in the texture, from the
     * `SurfaceTexture`'s matrix. That matrix maps the picture a texel or
     * two short of a cropped edge, so a filter would not bleed in what is
     * past it: here each edge is put back where it is, so a pixel is read
     * at its own texel's center and one to one is exact.
     */
    private fun mapTexels(pw: Int, ph: Int) {
        val m = matrix
        if (m[1] == 0f && m[4] == 0f) {
            exactAxis(pw, m[0], m[12])?.let { (b, at) ->
                m[0] = pw / b
                m[12] = at / b
            }
            // Down the picture the matrix runs from its foot: it maps the
            // top at m[5] + m[13], and the height as -m[5].
            exactAxis(ph, -m[5], m[5] + m[13])?.let { (b, at) ->
                m[5] = -ph / b
                m[13] = (at + ph) / b
            }
        }
        // Stream pixel (i, j)'s center at origin + i * stepX + j * stepY,
        // with (0, 0) the top-left pixel.
        val hx = 0.5f / pw
        val hy = 0.5f / ph
        GLES30.glUniform2f(uOrigin, m[0] * hx + m[4] * (1 - hy) + m[12], m[1] * hx + m[5] * (1 - hy) + m[13])
        GLES30.glUniform2f(uStepX, m[0] / pw, m[1] / pw)
        GLES30.glUniform2f(uStepY, -m[4] / ph, -m[5] / ph)
    }

    /**
     * One axis's buffer length and the picture's first texel on it, from
     * the matrix's `scale` and `offset` there and the picture's `length`
     * in pixels; null when it cannot be told. The matrix shrinks a
     * cropped axis by a texel at each end for YUV, half one for RGB.
     */
    private fun exactAxis(length: Int, scale: Float, offset: Float): Pair<Float, Float>? {
        if (scale <= 0f) return null
        if (abs(scale - 1f) < 1e-6f && abs(offset) < 1e-6f) return null
        var best: Pair<Float, Float>? = null
        var bestScore = 0.05f
        for (shrink in SHRINKS) {
            val buffer = (length - 2 * shrink) / scale
            val first = offset * buffer - shrink
            val score = abs(buffer - buffer.roundToInt()) + abs(first - first.roundToInt())
            if (first > -0.5f && buffer >= length - 0.5f && score < bestScore) {
                bestScore = score
                best = buffer.roundToInt().toFloat() to first.roundToInt().toFloat()
            }
        }
        return best
    }

    private fun beginQuery(): Int {
        val i = queryNext
        if (queryBusy[i]) collect(i, wait = false)
        if (queryBusy[i]) return -1
        queryNext = (i + 1) % QUERIES
        GLES30.glBeginQuery(TIME_ELAPSED, queries[i])
        queryBusy[i] = true
        return i
    }

    /** A finished query's time, kept; never waits for the GPU. */
    private fun collect(i: Int, wait: Boolean) {
        if (!wait) {
            GLES30.glGetQueryObjectuiv(queries[i], GLES30.GL_QUERY_RESULT_AVAILABLE, result, 0)
            if (result[0] == 0) return
        }
        GLES30.glGetQueryObjectuiv(queries[i], GLES30.GL_QUERY_RESULT, result, 0)
        queryBusy[i] = false
        if (gpuCount < SAMPLES) gpuNs[gpuCount++] = result[0].toLong() and 0xffffffffL
    }

    /** Said in the log every few seconds: how long a picture waited here, and the GPU's time for it. */
    private fun measure(scale: Float) {
        val now = SystemClock.elapsedRealtimeNanos()
        if (since == 0L) since = now
        if (lagCount < SAMPLES) lagNs[lagCount++] = now - pendingSince
        drawn++
        lastScale = scale
        if (now - since < PERIOD_NS) return
        for (i in 0 until QUERIES) if (queryBusy[i]) collect(i, wait = false)
        fun at(values: LongArray, n: Int, q: Double): Double {
            if (n == 0) return 0.0
            java.util.Arrays.sort(values, 0, n)
            return values[((n - 1) * q).toInt()] / 1e6
        }
        Log.i(
            "pace",
            "present: %d pictures at %.2fx in %.1f s; came to swapped p50 %.2f ms p95 %.2f ms; GPU %s".format(
                drawn, lastScale, (now - since) / 1e9, at(lagNs, lagCount, 0.5), at(lagNs, lagCount, 0.95),
                if (gpuCount == 0) "not measured" else "p50 %.2f ms p95 %.2f ms max %.2f ms".format(
                    at(gpuNs, gpuCount, 0.5), at(gpuNs, gpuCount, 0.95), at(gpuNs, gpuCount, 1.0),
                ),
            ),
        )
        since = now
        drawn = 0
        gpuCount = 0
        lagCount = 0
    }

    /** Lets go of everything: the decoder has stopped drawing onto [input]. */
    fun close() {
        val done = CountDownLatch(1)
        handler.post {
            try {
                detach()
                runCatching { input.release() }
                runCatching { frames.release() }
                EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
                EGL14.eglDestroySurface(display, idle)
                EGL14.eglDestroyContext(display, context)
                EGL14.eglReleaseThread()
            } finally {
                done.countDown()
            }
        }
        done.await(2, TimeUnit.SECONDS)
        thread.quitSafely()
    }

    companion object {
        private const val TIME_ELAPSED = 0x88BF // GL_TIME_ELAPSED_EXT
        private const val QUERIES = 4
        private const val SAMPLES = 2048
        private const val PERIOD_NS = 5_000_000_000L
        private const val STALE_NS = 250_000_000L

        /** More buffers than a surface has. */
        private const val BUFFERS = 4
        private val SHRINKS = floatArrayOf(1f, 0.5f)

        /** A presenter, or null where this device's GPU cannot run one (the picture then goes straight to the view). */
        fun create(): Presenter? {
            val made = Presenter()
            val done = CountDownLatch(1)
            var failure: Throwable? = null
            made.handler.post {
                try {
                    made.setUp()
                } catch (e: Throwable) {
                    failure = e
                } finally {
                    done.countDown()
                }
            }
            if (!done.await(2, TimeUnit.SECONDS) || failure != null) {
                Log.w("pace", "present: no sharp scaler here (${failure?.message ?: "it took too long to start"}); the system scales the picture")
                made.thread.quitSafely()
                return null
            }
            return made
        }

        private const val VERTEX = """#version 300 es
void main() {
    vec2 p = vec2(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? 3.0 : -1.0);
    gl_Position = vec4(p, 0.0, 1.0);
}
"""

        /**
         * The filter every viewer uses (docs/architecture.md, "The Picture
         * at Another Size"), as `crates/pace-viewer/shaders/scale.wgsl`
         * runs it on the desktop: Catmull-Rom, widened by the scale when
         * the picture is smaller, each result held between the stream
         * pixels under the kernel's positive part so text gets no halo.
         * The sampler gives RGB (a 4:2:0 picture's chroma it filters), and
         * every channel goes through the filter.
         */
        private const val FRAGMENT = """#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
precision highp int;
uniform samplerExternalOES uSource;
// The picture's size in stream pixels.
uniform vec2 uSize;
// Where it is drawn: left, top, width and height in the target's pixels, from its top-left corner.
uniform vec4 uRect;
uniform float uHeight;
// 1 at one stream pixel on one screen pixel: each pixel as it is.
uniform int uExact;
uniform vec3 uGround;
// Stream pixel (i, j)'s center in the texture: uOrigin + i * uStepX + j * uStepY.
uniform vec2 uOrigin;
uniform vec2 uStepX;
uniform vec2 uStepY;
out vec4 color;

// Catmull-Rom: B = 0, C = 1/2.
float weight(float x) {
    float a = abs(x);
    if (a < 1.0) return (1.5 * a - 2.5) * a * a + 1.0;
    if (a < 2.0) return ((-0.5 * a + 2.5) * a - 4.0) * a + 2.0;
    return 0.0;
}

vec3 pixel(float i, float j) {
    return texture(uSource, uOrigin + i * uStepX + j * uStepY).rgb;
}

void main() {
    // This pixel's center, from the picture's top-left corner.
    vec2 q = vec2(gl_FragCoord.x, uHeight - gl_FragCoord.y) - uRect.xy;
    if (q.x < 0.0 || q.y < 0.0 || q.x >= uRect.z || q.y >= uRect.w) {
        color = vec4(uGround, 1.0);
        return;
    }
    // Screen pixels per stream pixel, and this pixel's center in the
    // stream, where stream pixel i's center is i.
    vec2 k = uRect.zw / uSize;
    vec2 c = q / k - 0.5;
    vec2 edge = uSize - 1.0;
    if (uExact == 1) {
        vec2 at = clamp(floor(c + 0.5), vec2(0.0), edge);
        color = vec4(pixel(at.x, at.y), 1.0);
        return;
    }
    // The kernel's stretch: 1 when larger, the scale when smaller (no
    // less than a quarter: 16 taps a side at most).
    vec2 s = clamp(k, vec2(0.25), vec2(1.0));
    vec2 reach = 2.0 / s;
    ivec2 first = ivec2(floor(c - reach)) + 1;
    ivec2 last = ivec2(ceil(c + reach)) - 1;
    vec3 sum = vec3(0.0);
    float total = 0.0;
    vec3 lo = vec3(1.0);
    vec3 hi = vec3(0.0);
    for (int j = first.y; j <= last.y; j++) {
        float dy = (float(j) - c.y) * s.y;
        float wy = weight(dy);
        float y = clamp(float(j), 0.0, edge.y);
        for (int i = first.x; i <= last.x; i++) {
            float dx = (float(i) - c.x) * s.x;
            float w = weight(dx) * wy;
            vec3 v = pixel(clamp(float(i), 0.0, edge.x), y);
            sum += w * v;
            total += w;
            // The stream pixels under the kernel's positive part: at a
            // larger size, the two each way nearest.
            if (abs(dx) < 1.0 && abs(dy) < 1.0) {
                lo = min(lo, v);
                hi = max(hi, v);
            }
        }
    }
    color = vec4(clamp(clamp(sum / total, lo, hi), 0.0, 1.0), 1.0);
}
"""
    }
}
