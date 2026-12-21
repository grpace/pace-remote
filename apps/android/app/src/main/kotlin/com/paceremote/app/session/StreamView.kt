package com.paceremote.app.session

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PointF
import android.graphics.RectF
import android.os.SystemClock
import android.view.Choreographer
import android.util.Log
import android.graphics.SurfaceTexture
import android.view.InputDevice
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.TextureView
import android.view.View
import android.widget.FrameLayout
import android.widget.ImageView
import androidx.activity.OnBackPressedCallback
import androidx.activity.OnBackPressedDispatcher
import androidx.activity.findViewTreeOnBackPressedDispatcherOwner
import androidx.compose.ui.graphics.toArgb
import com.paceremote.app.Kit
import com.paceremote.app.MotionKind
import com.paceremote.app.Settings
import com.paceremote.app.Settings.TouchMode
import com.paceremote.app.Tokens
import uniffi.pace_client.CursorImage
import uniffi.pace_client.GestureMode
import uniffi.pace_client.GestureSettings
import uniffi.pace_client.MouseButton
import uniffi.pace_client.Session
import uniffi.pace_client.StreamPoint
import uniffi.pace_client.TouchAction
import uniffi.pace_client.TouchPoint
import uniffi.pace_client.ViewArea
import uniffi.pace_client.followPointer
import uniffi.pace_client.pointerPointsPerPixel
import uniffi.pace_client.keepFieldInView
import uniffi.pace_client.pointerDrawnAt
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** How long after a mouse's back button changes its Back key may still come. */
private const val BACK_KEY_MS = 400L

/** How long the panel stays at its fastest after the pointer's last step: the drawn pointer has caught up by then. */
private const val STEER_HOLD_MS = 500L

/**
 * The remote desktop and the touches on it.
 *
 * One transform serves drawing and input: `pictureRect`, where the stream
 * sits in this view. The video surface is laid out on that rectangle, and
 * every touch is turned into a fraction of the stream through the same
 * rectangle, so a tap lands where it appears at any zoom. Everything here
 * is in the view's own pixels.
 */
@SuppressLint("ViewConstructor", "ClickableViewAccessibility")
class StreamView(context: Context) : FrameLayout(context) {
    private val surfaceView = SurfaceView(context)

    /**
     * The picture in a tile beside others. A `SurfaceView` draws behind
     * the window, where no view clips it, so a zoomed one would show
     * through the next tile; a `TextureView` is an ordinary view, clipped
     * to its tile, at the cost of a frame through the app's own drawing.
     */
    private val textureView = TextureView(context)
    private var textureSurface: Surface? = null
    private val pictureView: View get() = if (whole) textureView else surfaceView
    private val cursorView = ImageView(context)
    private val marks = TouchMarksView(context)

    /**
     * Where the picture is shown in the view's surface, with the kit's
     * picture ground around it, and whether at another size than the
     * stream's.
     */
    val spot = Spot(GROUND)

    /**
     * The picture goes through the sharp filter (`Presenter`), as it is
     * shown at another size: its surface covers this whole view, and the
     * presenter draws the picture at `pictureRect` in it, at the size it is
     * shown, so the system composes it one to one. Otherwise (one stream
     * pixel on one screen pixel, or the linear scaler) the surface is laid
     * out on `pictureRect` and the decoder draws straight onto it.
     */
    private var sharp = false
        set(value) {
            if (field == value) return
            field = value
            place()
        }

    /** The window's ground over the picture until the first one comes, which fades it away. */
    private val veil = View(context)

    /** The field the on-screen keyboard types into, and hardware keys. */
    val keyboardView = KeyboardView(context)
    val keyboard = Keyboard()

    /** Sends input; null once the session has ended. */
    var session: () -> Session? = { null }

    /** The picture's surface came, or went. */
    var onSurface: ((Surface?) -> Unit)? = null

    private val density = resources.displayMetrics.density
    private fun dp(value: Float) = value * density

    var mode = TouchMode.DIRECT
        set(value) {
            if (field == value) return
            field = value
            configureGestures()
            showCursorIfNeeded()
            centerPointer()
        }

    /** The decoded picture's size in pixels. Zero until the first frame. */
    var pictureW = 0f
        private set
    var pictureH = 0f
        private set

    /**
     * The full-size picture the view was last set up for. A picture the
     * host made smaller for a slow network, and its return to this size,
     * keep the zoom and the place the person moved to.
     */
    private var fullW = 0f
    private var fullH = 0f

    /** A decoded picture of a new size: `reduced` when the host made it smaller for the network. */
    fun setPicture(width: Int, height: Int, reduced: Boolean) {
        val w = width.toFloat()
        val h = height.toFloat()
        if (w == pictureW && h == pictureH) return
        val first = pictureW == 0f
        pictureW = w
        pictureH = h
        if (first || !(reduced || (w == fullW && h == fullH))) resetZoom() else place()
        if (!reduced) {
            fullW = w
            fullH = h
        }
        if (first) {
            showCursorIfNeeded()
            centerPointer()
            // The session's first picture fades in from the ground; every
            // later one is there at once (brand/README.md, "Motion").
            veil.animate()
                .alpha(0f)
                .setDuration(Kit.motionMs(MotionKind.ENTER, Kit.reducedMotion(context)).toLong())
                .setInterpolator(Kit.interpolator)
                .withEndAction { veil.visibility = View.GONE }
        }
    }

    /**
     * In an all-monitors picture, where each monitor sits (fractions of
     * the picture) and the one the view starts on; null for one monitor.
     */
    var monitorPlaces: Pair<List<RectF>, Int>? = null
        set(value) {
            if (field == value) return
            field = value
            resetZoom()
        }

    /** Whether two fingers held on the picture switch between one monitor and all of them. */
    var picksMonitors = false
        set(value) {
            if (field == value) return
            field = value
            configureGestures()
        }

    /** Two fingers were held still on the picture, at this fraction of it. */
    var onMonitorHold: ((PointF) -> Unit)? = null

    /** A tap or click reached the computer, at this fraction of the picture. */
    var onClicked: ((PointF) -> Unit)? = null

    /**
     * Where the host says text is being typed (the caret or the field), as
     * fractions of the stream, when a focus hint said so. Without one, the
     * pointer stands for it: the tap or click that chose the field landed
     * there.
     */
    var focus: RectF? = null
        set(value) {
            if (field == value) return
            field = value
            // Another field, or the caret moving on: kept in view again, even
            // after the person moved the view.
            if (value != null) typingPanned = false
            keepTypingInView()
        }

    /** The room at the bottom the on-screen keyboard and its key row cover, in pixels. */
    var keyboardCover = 0f
        set(value) {
            if (field == value) return
            field = value
            place()
            keepTypingInView()
        }

    /** Whether the on-screen keyboard is up. */
    var typing = false
        set(value) {
            if (field == value) return
            field = value
            keepTypingInView()
        }

    /**
     * A tile beside others: the picture goes through [textureView], which
     * its tile clips, so it can be zoomed there too.
     */
    var whole = false
        set(value) {
            if (field == value) return
            field = value
            textureView.visibility = if (value && !projecting) View.VISIBLE else View.GONE
            surfaceView.visibility = if (!value && !projecting) View.VISIBLE else View.INVISIBLE
            onSurface?.invoke(surface)
            configureGestures()
            place()
        }

    /**
     * While the touch controller is up: the room a picture of this size is
     * fitted in, between its controls, or null for the whole view.
     */
    var padRoom: ((Float, Float) -> RectF?)? = null
        set(value) {
            if (field === value) return
            field = value
            padToggled = true
            place()
        }

    /** The touch controller came or went: the view starts over for the new room. */
    private var padToggled = false

    /** The touch controller's controls moved: the picture's room may have. */
    fun padChanged() = place()

    /** Room kept at the bottom for the folded Session Bar while it sits there. */
    var pillReserve = 0f
        set(value) {
            if (field == value) return
            field = value
            place()
        }

    /** The safe area: what the system's bars and a cutout leave. */
    var insets = RectF()
        set(value) {
            if (field == value) return
            field = RectF(value)
            place()
        }

    /**
     * The display's top corner, in pixels, for a picture on a laptop's lid:
     * the picture's top corners turn with it where they lie inside its
     * curve (`roundLid`). 0 elsewhere.
     */
    var lidCorner = 0f
        set(value) {
            if (field == value) return
            field = value
            place()
        }

    /** The picture sits on the crease, as a laptop's screen sits on its hinge. */
    var restsOnHinge = false
        set(value) {
            if (field == value) return
            field = value
            place()
        }

    /** 1 shows the whole picture; more magnifies it. */
    private var zoom = 1f

    /** The most a pinch magnifies: 8, or twice the start view of a wide all-monitors picture. */
    private var zoomLimit = 8f

    /** Where the zoomed picture's top-left corner sits in this view. */
    private var zoomX = 0f
    private var zoomY = 0f

    /** The person zoomed or moved the view since it was last set up. */
    private var viewMoved = false

    /**
     * The person moved the view while the keyboard was up: what is typed into
     * is no longer kept in view, and the view stays theirs when the keyboard
     * goes down.
     */
    private var typingPanned = false

    /** The view when the keyboard came up (zoom and its origin), which comes back when it goes down unless the person moved it meanwhile. */
    private var beforeTyping: Triple<Float, Float, Float>? = null

    /**
     * While the keyboard is up, how far a picture fitted whole is raised: it
     * keeps its size, and only rises as far as what is typed into needs to
     * clear the keyboard.
     */
    private var typingLift = 0f

    /** The room the picture had at the last layout, the fitted width then, and the stream point at its middle. */
    private var lastArea: RectF? = null
    private var lastBaseWidth = 0f
    private var lastCenter = PointF(0.5f, 0.5f)

    private var cursorHotX = 0f
    private var cursorHotY = 0f
    private var cursorW = 0f
    private var cursorH = 0f
    private var hasHostCursor = false

    /** Where this device last put the pointer, as a fraction of the stream. */
    private var pointer = PointF(0.5f, 0.5f)

    /**
     * Where the pointer is drawn this display frame, as the shared core says
     * (`pointerDrawn`): where this device steered it, along its path, or
     * where the computer says it is once someone else moved it. Null while
     * neither is known, when it is drawn at [pointer].
     */
    private var drawnPointer: PointF? = null

    /** Someone else moved the pointer last: it is drawn, never worn by the mouse. */
    private var othersPointer = false

    /** When this device last steered the pointer: the view follows a pointer it steers, not one someone else moves. */
    private var steeredAt = 0L

    /**
     * A finger started steering the pointer (true), or has been still for
     * [STEER_HOLD_MS] (false): the panel runs at its fastest meanwhile
     * (`VideoDecoder.steerRate`), so the pointer drawn each frame glides.
     */
    var onSteering: ((Boolean) -> Unit)? = null
    private var steering = false

    /** The pointer moved: for a display plugged into the device, which draws it there. */
    var onPointer: ((PointF) -> Unit)? = null

    /** Each display frame: the pointer where the shared core draws it at the frame's time. */
    private val frames = object : Choreographer.FrameCallback {
        override fun doFrame(frameTimeNanos: Long) {
            if (!isAttachedToWindow) return
            if (steering && SystemClock.uptimeMillis() - steeredAt > STEER_HOLD_MS) steer(false)
            // The frame's time is on the clock touches' times are on.
            drawPointer(frameTimeNanos / 1_000_000.0)
            Choreographer.getInstance().postFrameCallback(this)
        }
    }

    /**
     * The picture is drawn on a display plugged into the device, not here:
     * this view is its trackpad (one finger steers, whatever the touch
     * mode), draws nothing, and leaves the size asked of the host to that
     * display.
     */
    var projecting = false
        set(value) {
            if (field == value) return
            field = value
            pictureView.visibility = if (value) View.INVISIBLE else View.VISIBLE
            wearCursor()
            configureGestures()
            if (!value) {
                showCursorIfNeeded()
                place()
            }
        }

    /** A finger came down on the picture: among screens side by side, this one has the keys now. */
    var onTouched: (() -> Unit)? = null

    /** A swipe in from the left (-1) or the right (1) edge of the screen. */
    var onEdgeSwipe: ((Int) -> Unit)? = null

    /** Whether edge swipes are taken: while more than one thing is open on a phone. */
    var edgeSwipes = false
        set(value) {
            if (field == value) return
            field = value
            configureGestures()
        }

    /**
     * Whether the picture is a screen the computer made for this device.
     * Until the computer says otherwise it is the shape the hello gave, so a
     * session opening on an added screen never asks for another.
     */
    var madeForThisDevice = true
        set(value) {
            if (field == value) return
            field = value
            reportDisplaySize()
        }

    /** The view's size in pixels changed: width and height as the picture is shown now. */
    var onDisplaySize: ((Int, Int) -> Unit)? = null
    private var reportedDisplay: Pair<Int, Int>? = null

    init {
        // The kit's picture ground, graphite 950, around a picture of another shape.
        setBackgroundColor(GROUND)
        addView(surfaceView, LayoutParams(1, 1))
        textureView.visibility = View.GONE
        addView(textureView, LayoutParams(1, 1))
        textureView.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
            override fun onSurfaceTextureAvailable(texture: SurfaceTexture, width: Int, height: Int) {
                textureSurface = Surface(texture)
                if (whole) onSurface?.invoke(textureSurface)
            }

            override fun onSurfaceTextureSizeChanged(texture: SurfaceTexture, width: Int, height: Int) = spot.resized(width, height)

            override fun onSurfaceTextureDestroyed(texture: SurfaceTexture): Boolean {
                if (whole) onSurface?.invoke(null)
                textureSurface?.release()
                textureSurface = null
                return true
            }

            override fun onSurfaceTextureUpdated(texture: SurfaceTexture) {}
        }
        // The picture's ground, as around any picture (tokens.json, "picture").
        veil.setBackgroundColor(Kit.pictureGround.toArgb())
        veil.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        addView(veil, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        cursorView.visibility = View.GONE
        cursorView.scaleType = ImageView.ScaleType.FIT_XY
        addView(cursorView, LayoutParams(1, 1))
        // The field lives in the key row's typing preview (`KeyRow`),
        // which takes it each time it appears.
        keyboardView.keyboard = keyboard
        // The system hands a locked mouse to whatever has the focus, which
        // is this field while the keyboard is up.
        keyboardView.setOnCapturedPointerListener { _, event -> captured(event) }
        addView(marks, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        surfaceView.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) {
                if (!whole) onSurface?.invoke(holder.surface)
            }

            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = spot.resized(width, height)

            override fun surfaceDestroyed(holder: SurfaceHolder) {
                if (!whole) onSurface?.invoke(null)
            }
        })
        spot.onThrough = { sharp = it }
        isFocusable = true
        isFocusableInTouchMode = true
        // A mouse's own pointer hides over the desktop: the remote one is drawn.
        pointerIcon = PointerIcon.getSystemIcon(context, PointerIcon.TYPE_NULL)
    }

    /** The picture's surface now, when it has one. */
    val surface: Surface?
        get() = (if (whole) textureSurface else surfaceView.holder.surface)?.takeIf { it.isValid }

    // MARK: The Transform

    /**
     * What can be seen: the view, less the on-screen keyboard and the
     * folded Session Bar's room. Zoomed in, the pill's room stays out of it
     * wherever the pill sits, so the picture's last line can be moved above
     * the pill; fitted whole, only where the room is kept for it, or while
     * the keyboard is up, when the pill rests on it and a field raised above
     * the keyboard must clear it too.
     */
    private fun visibleArea(): RectF {
        val typing = keyboardCover > 0f
        // While typing, only where that leaves a line or two of the picture to
        // see: on a phone held sideways the keyboard leaves little more than the pill.
        val roomy = !typing || height - keyboardCover - pillReserve >= dp(40f)
        val pill = if ((zoom > 1f || keepsPillRoom() || typing) && roomy) pillReserve else 0f
        val bottom = height - max(keyboardCover, 0f) - pill
        return RectF(0f, 0f, width.toFloat(), max(0f, bottom))
    }

    /** The safe area as a rectangle of this view. */
    private fun safeArea() = RectF(insets.left, insets.top, width - insets.right, height - insets.bottom)

    /**
     * Whether the picture's room ends above the folded Session Bar: where
     * that costs the picture nothing (held upright, a wide picture is
     * narrower than its room and the room under it is empty anyway). Where
     * it would make the picture smaller (held sideways), the picture takes
     * the whole height, and the pill floats over its foot and rests out of
     * sight as it does in full screen.
     */
    private fun keepsPillRoom(): Boolean {
        if (pillReserve <= 0f || pictureW <= 0 || pictureH <= 0) return true
        val whole = safeArea()
        val kept = RectF(whole).apply { bottom = max(top, min(bottom, height - pillReserve)) }
        fun scale(r: RectF) = min(r.width() / pictureW, r.height() / pictureH)
        return scale(kept) >= scale(whole) - 0.0001f
    }

    /**
     * The room the picture is fitted in: the safe area, ending above the
     * folded Session Bar's room where that costs nothing; with the touch
     * controller up, the room between its controls where it has one.
     */
    private fun contentArea(): RectF {
        if (pictureW > 0 && pictureH > 0) padRoom?.invoke(pictureW, pictureH)?.let { return it }
        wholeGlass()?.let { return it }
        val area = safeArea()
        if (keepsPillRoom()) area.bottom = max(area.top, min(area.bottom, height - pillReserve))
        return area
    }

    /**
     * The whole view, when it covers the display (full screen) and the
     * picture has the display's own shape, as an added screen made for
     * this device does: drawn under the system's bars and cut by its
     * corners, as a monitor's picture fills its glass, instead of fitted a
     * little smaller inside the safe area with bars around it.
     */
    private fun wholeGlass(): RectF? {
        if (pictureW <= 0 || pictureH <= 0 || width <= 0 || height <= 0) return null
        val whole = android.util.DisplayMetrics()
        @Suppress("DEPRECATION")
        display?.getRealMetrics(whole)
        if (abs(whole.widthPixels - width) > 1 || abs(whole.heightPixels - height) > 1) return null
        val shape = (pictureW / pictureH) / (width.toFloat() / height)
        return if (abs(shape - 1f) < 0.01f) RectF(0f, 0f, width.toFloat(), height.toFloat()) else null
    }

    /** The whole picture fitted in `area`, centered (on a laptop's lid, at its bottom edge). */
    private fun fit(area: RectF): RectF {
        if (pictureW <= 0 || pictureH <= 0 || area.width() <= 0 || area.height() <= 0) return RectF()
        val scale = min(area.width() / pictureW, area.height() / pictureH)
        val w = pictureW * scale
        val h = pictureH * scale
        val left = area.centerX() - w / 2
        val top = if (restsOnHinge) area.bottom - h else area.centerY() - h / 2
        return RectF(left, top, left + w, top + h)
    }

    /** What zoom multiplies, so a zoomed picture keeps its size when the keyboard comes and goes. */
    private fun baseFit() = fit(contentArea())

    /**
     * The whole picture fitted inside the content area. The keyboard does not
     * shrink it, which on a phone held sideways left a sliver: it keeps its
     * size and is raised as far as typing needs ([typingLift]).
     */
    private fun fitRect(): RectF = baseFit().apply { offset(0f, -typingLift) }

    /** The most a picture fitted whole is raised: until its foot meets the top of the keyboard. */
    private fun typingLiftLimit(): Float = max(0f, baseFit().bottom - visibleArea().bottom)

    /**
     * Moves the picture by (`dx`, `dy`): a zoomed one anywhere that keeps it
     * covering what can be seen, one fitted whole only up and down, and only
     * while the keyboard covers part of it.
     */
    private fun movePicture(dx: Float, dy: Float) {
        if (zoom > 1f) {
            zoomX += dx
            zoomY += dy
            clampZoomOrigin()
        } else {
            typingLift = (typingLift - dy).coerceIn(0f, typingLiftLimit())
        }
        place()
    }

    private fun viewArea(r: RectF) = ViewArea(r.left.toDouble(), r.top.toDouble(), r.width().toDouble(), r.height().toDouble())

    /** Where the stream is drawn, in this view's pixels. */
    fun pictureRect(): RectF {
        if (zoom <= 1f) return fitRect()
        val base = baseFit()
        return RectF(zoomX, zoomY, zoomX + base.width() * zoom, zoomY + base.height() * zoom)
    }

    /** A point in this view as a fraction of the stream, clamped to it. */
    fun fraction(x: Float, y: Float): PointF {
        val r = pictureRect()
        if (r.width() <= 0 || r.height() <= 0) return PointF(0.5f, 0.5f)
        return PointF(((x - r.left) / r.width()).coerceIn(0f, 1f), ((y - r.top) / r.height()).coerceIn(0f, 1f))
    }

    private fun point(fraction: PointF): PointF {
        val r = pictureRect()
        return PointF(r.left + fraction.x * r.width(), r.top + fraction.y * r.height())
    }

    /**
     * The view a new picture starts with. In portrait a wide desktop
     * fitted to the width is a thin strip, so it starts zoomed to fill the
     * height instead, from its top-left corner, and is panned from there.
     * Every monitor as one picture starts on one monitor: the one last
     * shown alone, else the primary.
     */
    private fun resetZoom() {
        zoom = 1f
        zoomLimit = 8f
        viewMoved = false
        val area = contentArea()
        val base = baseFit()
        val portrait = area.height() > area.width()
        val monitors = monitorPlaces
        if (monitors != null && monitors.second in monitors.first.indices && base.height() > 0) {
            val place = monitors.first[monitors.second]
            val mw = base.width() * place.width()
            val mh = base.height() * place.height()
            var fill = area.height() / mh
            if (!portrait) fill = min(fill, area.width() / mw)
            if (fill > 1.05f) {
                zoom = fill
                zoomLimit = max(8f, fill * 2)
                val w = base.width() * zoom
                val h = base.height() * zoom
                val cornerX = place.left * w
                val cornerY = place.top * h
                if (portrait) {
                    zoomX = area.left - cornerX
                    zoomY = area.top - cornerY
                } else {
                    zoomX = area.centerX() - cornerX - place.width() * w / 2
                    zoomY = area.centerY() - cornerY - place.height() * h / 2
                }
            }
        } else if (portrait && base.height() > 0 && area.height() / base.height() > 1.05f) {
            zoom = min(area.height() / base.height(), 8f)
            zoomX = area.left
            zoomY = area.top
        }
        place()
        // Part of it is out of sight: the person is told how to see it.
        if (zoom > 1.05f) onOpenedZoomed?.invoke()
    }

    /** Keeps a zoomed picture covering the view: it moves until an edge meets the same edge of what can be seen. */
    private fun clampZoomOrigin() {
        val r = pictureRect()
        val base = baseFit()
        // On an axis where the picture is still smaller than the view, it
        // stays centered where the fitted picture is.
        fun clamp(origin: Float, size: Float, low: Float, length: Float, centered: Float): Float =
            if (size <= length) centered else origin.coerceIn(low + length - size, low)
        val area = visibleArea()
        zoomX = clamp(zoomX, r.width(), area.left, area.width(), base.centerX() - r.width() / 2)
        zoomY = clamp(zoomY, r.height(), area.top, area.height(), base.centerY() - r.height() / 2)
    }

    /**
     * While the on-screen keyboard is up, what is being typed into stays where
     * it is on the screen if it can be seen, or the picture moves the least
     * that brings it above the keyboard (`keepFieldInView`, the same on every
     * device): the field the host says has the focus, else the pointer, where
     * the tap or click that chose it landed. Once the person moves the view
     * themselves it is theirs until the keyboard goes down or the focus moves.
     * When the keyboard goes down, the view from before it came up comes back,
     * unless they moved it meanwhile.
     */
    fun keepTypingInView() {
        if (!typing) {
            beforeTyping?.let { (z, x, y) ->
                beforeTyping = null
                if (!typingPanned) {
                    zoom = z
                    zoomX = x
                    zoomY = y
                }
                typingLift = 0f
                place()
            }
            typingPanned = false
            return
        }
        if (beforeTyping == null) beforeTyping = Triple(zoom, zoomX, zoomY)
        if (typingPanned || pictureW <= 0f) return
        val r = pictureRect()
        val target = focus?.let {
            RectF(r.left + it.left * r.width(), r.top + it.top * r.height(), r.left + it.right * r.width(), r.top + it.bottom * r.height())
        } ?: point(drawnPointer ?: pointer).let { RectF(it.x, it.y, it.x, it.y) }
        val pan = keepFieldInView(viewArea(visibleArea()), viewArea(target), density.toDouble())
        if (pan.x == 0.0 && pan.y == 0.0) return
        movePicture(pan.x.toFloat(), pan.y.toFloat())
    }

    /** The person moved the view: a change of room keeps what they look at. */
    private fun personMovedView() {
        viewMoved = true
        if (typing) typingPanned = true
        onPersonMoved?.invoke()
    }

    /** A new picture opened zoomed in, part of it out of sight. */
    var onOpenedZoomed: (() -> Unit)? = null
    /** The person dragged or pinched the picture. */
    var onPersonMoved: (() -> Unit)? = null

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        place()
    }

    /** Lays the picture and the pointer out for the room there is now. */
    private fun place() {
        if (width == 0 || height == 0) return
        val area = contentArea()
        // The room changed (a rotation, the safe area, the pill's place):
        // a view the person never moved starts over for the new room; one
        // they zoomed or moved keeps its size on screen and what was in
        // the middle of it.
        val last = lastArea
        // The touch controller came or went: a new grip, so the picture is
        // fitted to its room again, whatever was zoomed before.
        if (padToggled && pictureW > 0 && last != area) {
            padToggled = false
            viewMoved = false
        }
        if (last != null && last != area && pictureW > 0) {
            lastArea = area
            if (!viewMoved) {
                resetZoom()
                return
            } else if (zoom > 1f) {
                keepView(area)
            }
        }
        if (zoom > 1f) clampZoomOrigin()
        typingLift = min(typingLift, typingLiftLimit())
        val r = pictureRect()
        val picture = pictureView
        val params = picture.layoutParams as LayoutParams
        val w = if (sharp) width else max(1, r.width().roundToInt())
        val h = if (sharp) height else max(1, r.height().roundToInt())
        if (params.width != w || params.height != h) {
            params.width = w
            params.height = h
            picture.layoutParams = params
        }
        sizePicture()
        picture.translationX = if (sharp) 0f else r.left
        picture.translationY = if (sharp) 0f else r.top
        roundLid(r)
        spot.set(width, height, r, scaled = pictureW > 0 && !oneToOne(r, pictureW, pictureH))
        placeCursor()
        if (mousePointing) wearCursor()
        lastArea = area
        lastBaseWidth = baseFit().width()
        lastCenter = fraction(area.centerX(), area.centerY())
        reportDisplaySize()
    }

    /**
     * On a laptop's lid, the picture's top corners concentric with the
     * display's where they lie inside its curve, and square on the hinge:
     * this view is clipped to the picture's outline, its bottom corners
     * below the view's foot. Elsewhere, or zoomed in, nothing is clipped.
     */
    private fun roundLid(r: RectF) {
        val radius = if (restsOnHinge && lidCorner > 0f && zoom <= 1f && r.width() > 0f) {
            val at = IntArray(2).also { getLocationOnScreen(it) }
            val inset = max(r.left + at[0], r.top + at[1])
            if (inset < lidCorner) max(lidCorner - inset, 0f) else 0f
        } else {
            0f
        }
        if (radius <= 0f) {
            if (clipToOutline) {
                clipToOutline = false
                outlineProvider = android.view.ViewOutlineProvider.BACKGROUND
            }
            return
        }
        val shape = RectF(r)
        outlineProvider = object : android.view.ViewOutlineProvider() {
            override fun getOutline(view: View, outline: android.graphics.Outline) {
                outline.setRoundRect(
                    shape.left.roundToInt(), shape.top.roundToInt(), shape.right.roundToInt(),
                    (shape.bottom + radius).roundToInt(), radius,
                )
            }
        }
        clipToOutline = true
        invalidateOutline()
    }

    /**
     * Gives the picture's surface the size its layout asks for, now. A
     * request for a layout made while this view is being laid out (it
     * just changed size: a tile, the side panel) is lost, and the picture
     * would keep its old size until something else asked.
     */
    private fun sizePicture() {
        val picture = pictureView
        val params = picture.layoutParams as LayoutParams
        if (picture.width == params.width && picture.height == params.height) return
        picture.measure(
            MeasureSpec.makeMeasureSpec(params.width, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(params.height, MeasureSpec.EXACTLY),
        )
        picture.layout(0, 0, params.width, params.height)
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        super.onLayout(changed, left, top, right, bottom)
        sizePicture()
    }

    /** After a change of room: the zoomed picture keeps its size on screen and its middle. */
    private fun keepView(area: RectF) {
        val base = baseFit()
        if (base.width() <= 0 || lastBaseWidth <= 0) return
        zoom = (zoom * lastBaseWidth / base.width()).coerceIn(1f, zoomLimit)
        if (zoom <= 1f) return
        zoomX = area.centerX() - lastCenter.x * base.width() * zoom
        zoomY = area.centerY() - lastCenter.y * base.height() * zoom
    }

    /** The whole display in pixels, the way it is held: the size a screen made for this device gets (`reportDisplaySize`). */
    fun madeScreenPixels(): Pair<Int, Int> {
        val whole = android.util.DisplayMetrics()
        @Suppress("DEPRECATION")
        display?.getRealMetrics(whole)
        return if (whole.widthPixels > 0) whole.widthPixels to whole.heightPixels else width to height
    }

    /** Tells a new session the size again. */
    fun resendDisplaySize() {
        reportedDisplay = null
        reportDisplaySize()
    }

    /**
     * What the host is asked for: this view's pixels, long side across, in
     * either orientation, so a turn of the device changes nothing on the
     * host and a zoomed portrait view is a screen's worth of pixels.
     */
    private fun reportDisplaySize() {
        if (projecting || width <= 0 || height <= 0) return
        // A made screen is the whole device's shape, the way it is held,
        // whatever size this window is: a window resized or a bar opened
        // must not make the computer remake it. Anything else is asked for
        // long side across, whichever way it is held.
        val size = if (madeForThisDevice && restsOnHinge) {
            // A laptop's lid: a screen made for this device is the lid's own
            // shape, so it fills the bezel one pixel to a pixel.
            val lid = safeArea()
            max(1, lid.width().roundToInt()) to max(1, lid.height().roundToInt())
        } else if (madeForThisDevice) {
            val whole = android.util.DisplayMetrics()
            @Suppress("DEPRECATION")
            display?.getRealMetrics(whole)
            if (whole.widthPixels > 0) whole.widthPixels to whole.heightPixels else width to height
        } else {
            max(width, height) to min(width, height)
        }
        if (reportedDisplay == size) return
        reportedDisplay = size
        onDisplaySize?.invoke(size.first, size.second)
    }

    // MARK: The Pointer

    fun setCursor(cursor: CursorImage) {
        val bitmap = cursor.toBitmap() ?: return
        cursorView.setImageBitmap(bitmap)
        cursorW = cursor.width.toFloat()
        cursorH = cursor.height.toFloat()
        cursorHotX = cursor.hotX.toFloat()
        cursorHotY = cursor.hotY.toFloat()
        hasHostCursor = true
        hostCursor = bitmap
        iconScale = 0f
        cursorView.visibility = View.VISIBLE
        placeCursor()
        wearCursor()
    }

    /** The host's pointer shape, for the system's own pointer to wear. */
    private var hostCursor: Bitmap? = null

    /** The computer draws the pointer into the picture (`Session.pointerDrawnHere`). */
    private var pointerInPicture = false

    /** The scale the system's pointer was last made at; 0 for not made. */
    private var iconScale = 0f

    /** A mouse is what points now: the system draws its pointer, with no delay. */
    private var mousePointing = false

    private fun useMouse(on: Boolean) {
        if (mousePointing == on) return
        mousePointing = on
        guardBack(on)
        wearCursor()
    }

    /**
     * With a mouse, the system's own pointer wears the host's shape at the
     * size the picture is shown, which moves with no delay at all; the drawn
     * one stands aside. It stays for fingers, for a pointer someone else is
     * moving, and for a picture on another display.
     */
    private fun wearCursor() {
        val image = hostCursor
        val wears = mousePointing && !projecting && image != null && !othersPointer
        cursorView.alpha = if (projecting || wears || pointerInPicture) 0f else 1f
        if (!wears || image == null || pictureW <= 0) {
            if (iconScale != 0f || image == null) {
                pointerIcon = PointerIcon.getSystemIcon(context, PointerIcon.TYPE_NULL)
                iconScale = 0f
            }
            return
        }
        val scale = pictureRect().width() / pictureW
        if (scale <= 0 || (iconScale > 0 && abs(scale / iconScale - 1) < 0.05f)) return
        iconScale = scale
        val w = max(1, (cursorW * scale).roundToInt())
        val h = max(1, (cursorH * scale).roundToInt())
        pointerIcon = PointerIcon.create(
            Bitmap.createScaledBitmap(image, w, h, true),
            (cursorHotX * scale).coerceIn(0f, w - 1f),
            (cursorHotY * scale).coerceIn(0f, h - 1f),
        )
    }

    /** In trackpad mode the pointer is always drawn: the host's shape once it sent one, an arrow until then. */
    private fun showCursorIfNeeded() {
        if (mode != TouchMode.TRACKPAD) return
        if (!hasHostCursor) {
            cursorView.setImageBitmap(arrow)
            cursorW = 16f
            cursorH = 24f
            cursorHotX = 0f
            cursorHotY = 0f
        }
        cursorView.visibility = View.VISIBLE
        placeCursor()
    }

    /** A plain arrow, white with a dark edge, for before the host's shape. */
    private val arrow: Bitmap by lazy {
        val bitmap = Bitmap.createBitmap(32, 48, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.scale(2f, 2f)
        val path = Path().apply {
            moveTo(1f, 1f)
            lineTo(1f, 19f)
            lineTo(6f, 14.5f)
            lineTo(9.5f, 22f)
            lineTo(12f, 21f)
            lineTo(8.5f, 13.5f)
            lineTo(14.5f, 13.5f)
            close()
        }
        canvas.drawPath(path, Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.WHITE })
        canvas.drawPath(
            path,
            Paint(Paint.ANTI_ALIAS_FLAG).apply {
                color = Color.BLACK
                style = Paint.Style.STROKE
                strokeWidth = 1.2f
            },
        )
        bitmap
    }

    /**
     * The remote pointer's shape at the pointer, at a pointer's usual size
     * whatever the zoom (the core's `pointerPointsPerPixel`, in dp).
     */
    private fun placeCursor() {
        if (cursorView.visibility != View.VISIBLE || pictureW <= 0) return
        val fitted = baseFit().width() / pictureW / density
        val scale = pointerPointsPerPixel(fitted.toDouble()).toFloat() * density
        // On the last pixel at most, so its tip shows at the right and bottom edges.
        val place = drawnPointer ?: pointer
        val drawn = pointerDrawnAt(StreamPoint(place.x.toDouble(), place.y.toDouble()), pictureW.toUInt(), pictureH.toUInt())
        val at = point(PointF(drawn.x.toFloat(), drawn.y.toFloat()))
        val params = cursorView.layoutParams as LayoutParams
        val w = max(1, (cursorW * scale).roundToInt())
        val h = max(1, (cursorH * scale).roundToInt())
        if (params.width != w || params.height != h) {
            params.width = w
            params.height = h
            cursorView.layoutParams = params
        }
        cursorView.translationX = at.x - cursorHotX * scale
        cursorView.translationY = at.y - cursorHotY * scale
    }

    /** Trackpad mode starts with the pointer in the middle of what is in view. */
    private fun centerPointer() {
        if (mode != TouchMode.TRACKPAD || pictureW <= 0) return
        val area = visibleArea()
        movePointer(fraction(area.centerX(), area.centerY()))
    }

    private fun movePointer(to: PointF) {
        pointer = to
        session()?.pointer(to.x.toDouble(), to.y.toDouble())
        drawPointer(SystemClock.uptimeMillis().toDouble())
    }

    /**
     * Each display frame, at its time: the pointer where the shared core
     * draws it, and a zoomed picture following a pointer this device steers,
     * so picture and pointer move together.
     */
    private fun drawPointer(timeMs: Double) {
        val session = session() ?: return
        val others = session.remotePointer() != null
        // The computer draws its own pointer into the picture for
        // Computer's Pointer, once it says so: none is drawn here then.
        val inPicture = !session.pointerDrawnHere()
        if (others != othersPointer || inPicture != pointerInPicture) {
            othersPointer = others
            pointerInPicture = inPicture
            ExternalDisplay.setPointerInPicture(inPicture)
            wearCursor()
        }
        val drawn = session.pointerDrawn(timeMs)?.let { PointF(it.x.toFloat(), it.y.toFloat()) }
        if (drawn == drawnPointer) return
        val before = drawnPointer
        drawnPointer = drawn
        onPointer?.invoke(drawn ?: pointer)
        if (before != null && drawn != null && mode == TouchMode.TRACKPAD && SystemClock.uptimeMillis() - steeredAt < 250) {
            val (w, h) = shownSize()
            follow((drawn.x - before.x) * w, (drawn.y - before.y) * h)
        }
        placeCursor()
    }

    // MARK: Touches

    /**
     * Fingers go through the recognizer every device shares (`TouchFeed`,
     * `pace-client`'s `touch.rs`), which says what to send and draw.
     */
    private val feed by lazy { TouchFeed(gestureSettings(), this) { perform(it) } }
    /** The trackpad under the crease of a foldable stood up like a laptop. */
    private var deckFeed: TouchFeed? = null

    /** The zoom and the place under the fingers when a pinch began. */
    private var pinchStart: Pair<Float, PointF>? = null

    /** What the recognizer is told of this view and the person's choices. */
    private fun gestureSettings(trackpad: Boolean = false) = GestureSettings(
        mode = if (trackpad || mode == TouchMode.TRACKPAD || projecting) GestureMode.TRACKPAD else GestureMode.DIRECT,
        unitsPerPoint = density.toDouble(),
        pointerSpeed = Settings.pointerSpeed.factor,
        naturalScrolling = Settings.naturalScrolling,
        tapAndDrag = Settings.tapAndDrag,
        threeFingerDrag = Settings.threeFingerDrag,
        zoomable = !trackpad && !projecting,
        picksMonitors = !trackpad && picksMonitors,
        edgeSwipes = !trackpad && edgeSwipes,
    )

    /** The mode or a choice changed: the recognizer follows at once. */
    fun configureGestures() {
        // On the touches' clock, so a tap's release or a hold under way keeps its wake.
        val now = android.os.SystemClock.uptimeMillis().toDouble()
        feed.apply(feed.gestures.setSettings(gestureSettings(), now))
        deckFeed?.let { it.apply(it.gestures.setSettings(gestureSettings(trackpad = true), now)) }
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE) return mouse(event)
        if (event.actionMasked == MotionEvent.ACTION_DOWN) onTouched?.invoke()
        useMouse(false)
        feed.gestures.setSurface(width.toDouble(), height.toDouble())
        feed.feed(event)
        return true
    }

    /** Does what the recognizer said. */
    private fun perform(action: TouchAction) {
        fun here(p: TouchPoint) = PointF(p.x.toFloat(), p.y.toFloat())
        when (action) {
            is TouchAction.PointerTo -> {
                val at = here(action.at)
                movePointer(fraction(at.x, at.y))
            }
            is TouchAction.PointerBy -> track(action.dx.toFloat(), action.dy.toFloat(), action.sinceMs, action.atMs)
            is TouchAction.Press -> {
                clicked()
                session()?.button(action.button, true)
            }
            is TouchAction.Release -> session()?.button(action.button, false)
            is TouchAction.Click -> {
                val at = action.at
                if (at != null) {
                    val p = here(at)
                    pointer = fraction(p.x, p.y)
                    clicked()
                    session()?.click(action.button, pointer.x.toDouble(), pointer.y.toDouble())
                } else {
                    // Where the computer's pointer is, which someone there
                    // may have moved since this device last did.
                    clicked()
                    session()?.button(action.button, true)
                    session()?.button(action.button, false)
                }
            }
            is TouchAction.Scroll -> session()?.wheel(action.dx, action.dy)
            is TouchAction.ZoomBegin -> {
                personMovedView()
                if (zoom <= 1f) {
                    val fitted = fitRect()
                    zoomX = fitted.left
                    zoomY = fitted.top
                }
                val at = here(action.at)
                pinchStart = zoom to fraction(at.x, at.y)
            }
            is TouchAction.Zoom -> pinchStart?.let { (start, anchor) ->
                val at = here(action.at)
                applyZoom(start * action.scale.toFloat(), anchor, at.x, at.y)
            }
            TouchAction.ZoomEnd -> {
                pinchStart = null
                // Said once a pinch ends, to tell which scale a picture of the screen was taken at.
                if (pictureW > 0) Log.i("pace", "view: the picture is shown at %.2fx".format(pictureRect().width() / pictureW))
            }
            is TouchAction.ChooseMonitor -> {
                val at = here(action.at)
                onMonitorHold?.invoke(fraction(at.x, at.y))
            }
            is TouchAction.EdgeSwipe -> onEdgeSwipe?.invoke(action.direction)
            // A gesture's tick, in the kit's one vocabulary.
            is TouchAction.Haptic -> com.paceremote.app.Haptics.selection(this)
            is TouchAction.Mark -> if (!projecting) {
                val at = action.at?.let(::here) ?: point(drawnPointer ?: pointer)
                marks.mark(at.x, at.y)
            }
            is TouchAction.Ring -> {
                val at = here(action.at)
                marks.ring(at.x, at.y, action.progress.toFloat())
            }
            TouchAction.RingEnd -> marks.hideRing()
            is TouchAction.DragChip -> {
                marks.chipTop = insets.top
                marks.chip(action.shown)
            }
        }
    }

    // MARK: Trackpad Mode

    /** The picture's width and height as drawn now, in this view's pixels: what a finger's movement is measured against, the same across as down. */
    private fun shownSize(): Pair<Float, Float> {
        // On another display the picture is not drawn here: the pointer
        // crosses it in about one width of this view.
        if (projecting && pictureW > 0f) return width.toFloat() to width * pictureH / pictureW
        val r = pictureRect()
        return r.width() to r.height()
    }

    /**
     * Moves the pointer by a finger's movement (the core's acceleration
     * already applied) made from [since] to [at] on the touches' clock. It is
     * drawn, and kept in view, at the next display frame.
     */
    private fun track(dx: Float, dy: Float, since: Double, at: Double) {
        val session = session() ?: return
        // The core works in points (a 160th of an inch), as a finger's
        // speed is the same on any screen.
        val (w, h) = shownSize()
        val p = session.trackpadMove(
            (dx / density).toDouble(), (dy / density).toDouble(),
            (w / density).toDouble(), (h / density).toDouble(),
            since, at,
        )
        pointer = PointF(p.x.toFloat(), p.y.toFloat())
        steeredAt = SystemClock.uptimeMillis()
        if (!steering) steer(true)
    }

    private fun steer(on: Boolean) {
        steering = on
        onSteering?.invoke(on)
    }

    /**
     * Zoomed in, the picture follows a pointer steered toward the edge, so it
     * stays comfortably in view: the core decides how far (`followPointer`,
     * the same on every device), and the picture moves in the same frame as
     * the pointer.
     */
    private fun follow(dx: Float, dy: Float) {
        if (projecting) return
        val at = point(drawnPointer ?: pointer)
        val pan = followPointer(
            viewArea(visibleArea()),
            viewArea(pictureRect()),
            TouchPoint(at.x.toDouble(), at.y.toDouble()),
            TouchPoint(dx.toDouble(), dy.toDouble()),
        )
        if (pan.x == 0.0 && pan.y == 0.0) return
        movePicture(pan.x.toFloat(), pan.y.toFloat())
        personMovedView()
    }

    /**
     * A click or press reached the picture: the computer's focus may be
     * elsewhere now, so the typing preview's text no longer stands for
     * what its field holds.
     */
    private fun clicked() {
        keyboard.resetPreview()
        onClicked?.invoke(pointer)
    }

    // MARK: Both Modes

    /** Zooms so the stream point `anchor` (a fraction) sits under (`x`, `y`). */
    private fun applyZoom(newZoom: Float, anchor: PointF, x: Float, y: Float) {
        zoom = newZoom.coerceIn(1f, zoomLimit)
        if (zoom > 1f) {
            // Zoomed, the picture goes where the pinch puts it.
            typingLift = 0f
            val base = baseFit()
            zoomX = x - anchor.x * base.width() * zoom
            zoomY = y - anchor.y * base.height() * zoom
            clampZoomOrigin()
        }
        place()
    }

    // MARK: A Trackpad of Its Own

    /**
     * Makes `surface` a trackpad for this session, as trackpad mode makes
     * the picture one, through the same recognizer. For the room under the
     * crease of a foldable stood up like a laptop.
     */
    @SuppressLint("ClickableViewAccessibility")
    fun addTrackpad(surface: View) {
        val pad = TouchFeed(gestureSettings(trackpad = true), surface) { perform(it) }
        deckFeed = pad
        surface.setOnTouchListener { view, event ->
            pad.gestures.setSurface(view.width.toDouble(), view.height.toDouble())
            pad.feed(event)
            true
        }
        // The pointer shows on the picture above, where it acts.
        cursorView.visibility = View.VISIBLE
        if (!hasHostCursor) showCursorIfNeededAlways()
    }

    private fun showCursorIfNeededAlways() {
        cursorView.setImageBitmap(arrow)
        cursorW = 16f
        cursorH = 24f
        cursorHotX = 0f
        cursorHotY = 0f
        cursorView.visibility = View.VISIBLE
        placeCursor()
    }

    // MARK: A Mouse or Trackpad Attached to the Device

    /** The mouse's buttons held on the host. */
    private val mouseHeld = mutableSetOf<MouseButton>()

    /** A press began on the picture, so its buttons are the computer's. */
    private var mouseOnPicture = false
    private var lastMouseX = Float.NaN
    private var lastMouseY = Float.NaN

    /**
     * Where a mouse is now: the pointer follows it, or with the picture on
     * another display, moves by as much as it moved here.
     */
    private fun pointMouse(x: Float, y: Float) {
        useMouse(true)
        if (projecting) {
            if (!lastMouseX.isNaN()) {
                val now = SystemClock.uptimeMillis().toDouble()
                track(x - lastMouseX, y - lastMouseY, now, now)
            }
            lastMouseX = x
            lastMouseY = y
        } else {
            movePointer(fraction(x, y))
        }
    }

    /**
     * A mouse, in either touch mode: the pointer follows it, its buttons
     * click and drag where the pointer is, and its wheel scrolls. The
     * buttons themselves arrive as `ACTION_BUTTON_PRESS` and `_RELEASE`
     * (`mouseGeneric`), one for each, so two can be held at once.
     */
    private fun mouse(event: MotionEvent): Boolean {
        sideButtons(event)
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                onTouched?.invoke()
                mouseOnPicture = true
                pointMouse(event.x, event.y)
            }
            MotionEvent.ACTION_MOVE -> pointMouse(event.x, event.y)
            MotionEvent.ACTION_UP -> {
                pointMouse(event.x, event.y)
                mouseOnPicture = false
            }
            MotionEvent.ACTION_CANCEL -> {
                releaseMouse()
                mouseOnPicture = false
            }
        }
        return true
    }

    private fun mouseButton(android: Int): MouseButton? = when (android) {
        MotionEvent.BUTTON_PRIMARY -> MouseButton.LEFT
        MotionEvent.BUTTON_SECONDARY -> MouseButton.RIGHT
        MotionEvent.BUTTON_TERTIARY -> MouseButton.MIDDLE
        MotionEvent.BUTTON_BACK -> MouseButton.BACK
        MotionEvent.BUTTON_FORWARD -> MouseButton.FORWARD
        else -> null
    }

    /** The side buttons down now, as `MotionEvent` button bits. */
    private var sideHeld = 0

    /**
     * A mouse's side buttons. Android makes no press event of them while no
     * main button is down: they show only in a motion event's button state,
     * and as a Back or Forward key.
     */
    private fun sideButtons(event: MotionEvent) {
        val now = event.buttonState and (MotionEvent.BUTTON_BACK or MotionEvent.BUTTON_FORWARD)
        val changed = now xor sideHeld
        if (changed == 0) return
        sideHeld = now
        for (bit in intArrayOf(MotionEvent.BUTTON_BACK, MotionEvent.BUTTON_FORWARD)) {
            if (changed and bit == 0) continue
            val button = mouseButton(bit) ?: continue
            if (bit == MotionEvent.BUTTON_BACK) backAt = SystemClock.uptimeMillis()
            if (now and bit != 0) pressMouse(button) else letGoMouse(button)
        }
    }

    /** When a mouse's back button last changed. */
    private var backAt = 0L
    private var backDispatcher: OnBackPressedDispatcher? = null

    /**
     * The Back key a mouse's back button also makes. On Android 13 and up
     * it goes straight to the window's back callback, past every view, and
     * its press comes before the motion event that names the button. So
     * while a mouse points at the picture this callback is first in line:
     * a Back that came with the button is dropped, and any other (the
     * system's gesture, say) goes on to whoever would have had it.
     */
    private val backGuard = object : OnBackPressedCallback(false) {
        override fun handleOnBackPressed() {
            val fromMouse = sideHeld and MotionEvent.BUTTON_BACK != 0 ||
                SystemClock.uptimeMillis() - backAt < BACK_KEY_MS
            if (fromMouse) return
            isEnabled = false
            backDispatcher?.onBackPressed()
            isEnabled = mousePointing
        }
    }

    private fun guardBack(on: Boolean) {
        backGuard.remove()
        backGuard.isEnabled = on
        if (!on) return
        // This view's own window's: a window of its own has its own Back.
        backDispatcher = findViewTreeOnBackPressedDispatcherOwner()?.onBackPressedDispatcher
        backDispatcher?.addCallback(backGuard)
    }

    private fun pressMouse(button: MouseButton) {
        if (!mouseHeld.add(button)) return
        clicked()
        session()?.button(button, true)
    }

    private fun letGoMouse(button: MouseButton) {
        if (mouseHeld.remove(button)) session()?.button(button, false)
    }

    private fun releaseMouse() {
        for (button in mouseHeld.toList()) letGoMouse(button)
    }

    /**
     * A mouse's hover, wheel and buttons, handed over by the window
     * (`PaceWindow`), since Compose keeps them from the views inside it.
     * False for a point outside this view, or a press that began on what
     * floats over it.
     */
    fun mouseGeneric(event: MotionEvent): Boolean {
        if (event.source and InputDevice.SOURCE_CLASS_POINTER == 0) return false
        if (event.getToolType(0) != MotionEvent.TOOL_TYPE_MOUSE) return false
        val place = IntArray(2)
        getLocationInWindow(place)
        val x = event.x - place[0]
        val y = event.y - place[1]
        val inside = x >= 0 && y >= 0 && x < width && y < height
        when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_MOVE -> {
                if (!inside) return false
                pointMouse(x, y)
                sideButtons(event)
            }
            MotionEvent.ACTION_HOVER_EXIT -> {
                lastMouseX = Float.NaN
                lastMouseY = Float.NaN
                return false
            }
            MotionEvent.ACTION_SCROLL -> {
                if (!inside) return false
                wheel(event)
            }
            MotionEvent.ACTION_BUTTON_PRESS -> {
                val button = mouseButton(event.actionButton) ?: return false
                // The side buttons come with no touch stream of their own,
                // so only where the pointer is says they are the picture's.
                val side = button == MouseButton.BACK || button == MouseButton.FORWARD
                if (!mouseOnPicture && !(side && inside)) return false
                pressMouse(button)
            }
            MotionEvent.ACTION_BUTTON_RELEASE -> {
                val button = mouseButton(event.actionButton) ?: return false
                if (button !in mouseHeld) return false
                letGoMouse(button)
            }
            else -> return false
        }
        return true
    }

    /** Scroll not yet sent: the wire carries whole 1/120ths of a notch. */
    private var wheelRestX = 0f
    private var wheelRestY = 0f

    /** A wheel's notches, or a trackpad's fine scroll, in fractions of one. */
    private fun wheel(event: MotionEvent) {
        wheelRestX += event.getAxisValue(MotionEvent.AXIS_HSCROLL) * 120
        wheelRestY += event.getAxisValue(MotionEvent.AXIS_VSCROLL) * 120
        val dx = wheelRestX.toInt()
        val dy = wheelRestY.toInt()
        wheelRestX -= dx
        wheelRestY -= dy
        if (dx != 0 || dy != 0) session()?.wheel(dx, dy)
    }

    // MARK: Lock the Mouse

    /** Offered each captured event first: a controller's touch surface is the game's. */
    var onControllerTouch: ((MotionEvent) -> Boolean)? = null

    /** The mouse was locked to this view, or let go: by the person or by the system. */
    var onMouseLock: ((Boolean) -> Unit)? = null

    /** Asks the system for the mouse's own movement, with its pointer gone: what a game or a 3D program reads. */
    fun lockMouse() {
        requestFocus()
        requestPointerCapture()
    }

    fun unlockMouse() {
        releasePointerCapture()
    }

    override fun onPointerCaptureChange(hasCapture: Boolean) {
        super.onPointerCaptureChange(hasCapture)
        if (!hasCapture) releaseMouse()
        lastPadX = Float.NaN
        lastPadY = Float.NaN
        onMouseLock?.invoke(hasCapture)
    }

    override fun onCapturedPointerEvent(event: MotionEvent): Boolean = captured(event)

    private var lastPadX = Float.NaN
    private var lastPadY = Float.NaN

    /**
     * The locked mouse: a mouse's samples are already how far it moved; a
     * trackpad's are where the finger is, so the difference is taken.
     */
    private fun captured(event: MotionEvent): Boolean {
        if (onControllerTouch?.invoke(event) == true) return true
        val session = session() ?: return true
        sideButtons(event)
        when (event.actionMasked) {
            MotionEvent.ACTION_MOVE -> {
                if (event.source and InputDevice.SOURCE_MOUSE_RELATIVE == InputDevice.SOURCE_MOUSE_RELATIVE) {
                    var dx = event.x
                    var dy = event.y
                    for (i in 0 until event.historySize) {
                        dx += event.getHistoricalX(i)
                        dy += event.getHistoricalY(i)
                    }
                    session.pointerMotion(dx.toDouble(), dy.toDouble())
                } else {
                    if (!lastPadX.isNaN()) session.pointerMotion((event.x - lastPadX).toDouble(), (event.y - lastPadY).toDouble())
                    lastPadX = event.x
                    lastPadY = event.y
                }
            }
            MotionEvent.ACTION_DOWN -> {
                lastPadX = event.x
                lastPadY = event.y
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                lastPadX = Float.NaN
                lastPadY = Float.NaN
            }
            MotionEvent.ACTION_BUTTON_PRESS -> mouseButton(event.actionButton)?.let { pressMouse(it) }
            MotionEvent.ACTION_BUTTON_RELEASE -> mouseButton(event.actionButton)?.let { letGoMouse(it) }
            MotionEvent.ACTION_SCROLL -> wheel(event)
        }
        return true
    }

    /** Lets go of everything held on the host: the app is leaving the front. */
    fun releaseAll() {
        keyboard.releaseHeldKeys()
        releaseMouse()
        sideHeld = 0
        mouseOnPicture = false
        feed.releaseAll()
        deckFeed?.releaseAll()
    }

    // MARK: Hardware Keyboard

    override fun onKeyDown(keyCode: Int, event: android.view.KeyEvent): Boolean =
        keyboard.hardwareKey(event) || super.onKeyDown(keyCode, event)

    override fun onKeyUp(keyCode: Int, event: android.view.KeyEvent): Boolean =
        keyboard.hardwareKey(event) || super.onKeyUp(keyCode, event)

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        Choreographer.getInstance().postFrameCallback(frames)
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        Choreographer.getInstance().removeFrameCallback(frames)
        if (steering) steer(false)
        feed.stop()
        deckFeed?.stop()
        guardBack(false)
        Log.i("pace", "stream view: detached")
    }
}

/** The kit's picture ground, graphite 950. */
private const val GROUND = Tokens.Picture.ground.toInt()

/** Whether `shown` holds a `width` by `height` picture at one stream pixel on one screen pixel, as the presenter judges it. */
internal fun oneToOne(shown: RectF, width: Float, height: Float): Boolean =
    abs(shown.width() - width) < 0.5f && abs(shown.height() - height) < 0.5f

/** A pointer's shape from the host, straight RGBA, as a bitmap; null for a malformed one. */
internal fun CursorImage.toBitmap(): Bitmap? {
    val w = width.toInt()
    val h = height.toInt()
    if (w <= 0 || h <= 0 || rgba.size < w * h * 4) return null
    val pixels = IntArray(w * h)
    for (i in 0 until w * h) {
        val o = i * 4
        pixels[i] = ((rgba[o + 3].toInt() and 0xFF) shl 24) or ((rgba[o].toInt() and 0xFF) shl 16) or
            ((rgba[o + 1].toInt() and 0xFF) shl 8) or (rgba[o + 2].toInt() and 0xFF)
    }
    return Bitmap.createBitmap(pixels, w, h, Bitmap.Config.ARGB_8888)
}
