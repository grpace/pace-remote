package com.paceremote.app.session

import android.annotation.SuppressLint
import android.app.Presentation
import android.content.Context
import android.graphics.RectF
import android.hardware.display.DisplayManager
import android.os.Bundle
import android.util.DisplayMetrics
import android.util.Log
import android.view.Display
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.ImageView
import androidx.activity.ComponentActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.setViewTreeLifecycleOwner
import androidx.lifecycle.setViewTreeViewModelStoreOwner
import androidx.savedstate.setViewTreeSavedStateRegistryOwner
import com.paceremote.app.Kit
import com.paceremote.app.KitText
import com.paceremote.app.Logo
import com.paceremote.app.PaceTheme
import com.paceremote.app.Prefs
import com.paceremote.app.Type
import uniffi.pace_client.CursorImage
import uniffi.pace_client.openWords
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * A display plugged into the device, or cast to (a tablet on a monitor or
 * a television): the computer's screen in front is shown there, whole, and
 * the device's own screen is its trackpad and keyboard.
 *
 * Android gives such a display to an app as a `Presentation`, a window of
 * its own there that takes no touches. It lives with a window of the app
 * that is on screen, and moves to another when that one leaves. Which
 * session shows there is the workspace's choice (`Workspace.refresh`): the
 * screen in front of the window last touched, while `wanted` is on.
 */
object ExternalDisplay {
    private const val KEY = "externalDisplay.wanted"

    /** A display is plugged in, and the app is on screen to use it. */
    var connected by mutableStateOf(false)
        private set

    /** Whether the screen in front is shown on it; remembered on this device. Off, it shows the app's mark and the picture stays here. */
    var wanted by mutableStateOf(true)
        private set

    /** The display's size in its own pixels, long side across: what the computer is asked for while its screen is there. */
    var pixels = 0 to 0
        private set

    /** The display's scale in percent, for a screen the computer makes at its size. */
    var scale = 100
        private set

    /** A display came or went, or the choice to use it changed. */
    var onChanged: (() -> Unit)? = null

    /** The app's windows on screen, the latest last. */
    private val owners = ArrayList<ComponentActivity>()
    private var shown: PicturePresentation? = null
    private var holder: SessionModel? = null
    private var manager: DisplayManager? = null

    private val listener = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(id: Int) = update()
        override fun onDisplayRemoved(id: Int) = update()
        override fun onDisplayChanged(id: Int) {
            if (id == shown?.display?.displayId) measure(shown!!.display)
        }
    }

    fun load(context: Context) {
        wanted = Prefs.of(context).getBoolean(KEY, true)
    }

    /** Show Here, or Show on the External Display. */
    fun toggle(context: Context) {
        wanted = !wanted
        Prefs.of(context).edit().putBoolean(KEY, wanted).apply()
        onChanged?.invoke()
    }

    /** A window of the app came on screen. */
    fun attach(activity: ComponentActivity) {
        owners.remove(activity)
        owners.add(activity)
        if (manager == null) {
            val found = activity.applicationContext.getSystemService(Context.DISPLAY_SERVICE) as DisplayManager
            found.registerDisplayListener(listener, com.paceremote.app.mainHandler)
            manager = found
        }
        update()
    }

    /** A window of the app left the screen. */
    fun detach(activity: ComponentActivity) {
        owners.remove(activity)
        update()
        if (owners.isEmpty()) {
            manager?.unregisterDisplayListener(listener)
            manager = null
        }
    }

    private fun update() {
        val owner = owners.lastOrNull()
        val display = manager?.getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION)?.firstOrNull()
            ?.takeIf { owner != null }
        val now = shown
        if (now != null && (now.owner !== owner || now.display.displayId != display?.displayId)) {
            runCatching { now.dismiss() }
            shown = null
        }
        if (shown == null && owner != null && display != null) {
            val next = PicturePresentation(owner, display)
            try {
                next.show()
                shown = next
                measure(display)
                Log.i("pace", "external display: connected, ${pixels.first} x ${pixels.second} pixels")
                holder?.externalViewChanged()
            } catch (e: WindowManager.InvalidDisplayException) {
                Log.w("pace", "external display: could not show there: ${e.message}")
            }
        }
        val on = shown != null
        if (on != connected) {
            if (!on) Log.i("pace", "external display: gone")
            connected = on
            onChanged?.invoke()
        }
    }

    private fun measure(display: Display) {
        val mode = display.mode
        pixels = max(mode.physicalWidth, mode.physicalHeight) to min(mode.physicalWidth, mode.physicalHeight)
        val metrics = DisplayMetrics()
        @Suppress("DEPRECATION")
        display.getRealMetrics(metrics)
        scale = (metrics.density * 100).roundToInt().coerceAtLeast(100)
    }

    /** Gives the display to `model`'s picture. False when no display is there. */
    fun claim(model: SessionModel): Boolean {
        val view = shown?.view ?: return false
        holder?.takeIf { it !== model }?.project(false)
        holder = model
        view.showing = true
        return true
    }

    /** Where the presenter draws the picture on the display. */
    val spot: Spot? get() = shown?.view?.spot

    /** `model` no longer shows there: the display goes back to the mark. */
    fun release(model: SessionModel) {
        if (holder !== model) return
        holder = null
        shown?.view?.showing = false
    }

    /** The surface on the display now, when it has one. */
    val surface: Surface? get() = shown?.view?.surface

    fun setPicture(width: Int, height: Int) {
        shown?.view?.setPicture(width, height)
    }

    fun setCursor(cursor: CursorImage) {
        shown?.view?.setCursor(cursor)
    }

    fun movePointer(x: Float, y: Float) {
        shown?.view?.movePointer(x, y)
    }

    /** The picture carries the computer's own pointer: none is drawn over it. */
    fun setPointerInPicture(on: Boolean) {
        shown?.view?.pointerInPicture = on
    }

    /** The display's surface came or went. */
    private fun surfaceChanged(surface: Surface?) {
        holder?.externalSurface(surface)
    }

    /** The app's window on the display. */
    private class PicturePresentation(val owner: ComponentActivity, display: Display) : Presentation(owner, display) {
        var view: ExternalPictureView? = null

        override fun onCreate(savedInstanceState: Bundle?) {
            super.onCreate(savedInstanceState)
            val picture = ExternalPictureView(context, owner) { surfaceChanged(it) }
            view = picture
            setContentView(picture)
            // A display showing a session stays on, as the device's own does.
            window?.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
    }
}

/**
 * What the display shows: the computer's picture, whole and centered, with
 * the remote pointer drawn on it as trackpad mode draws it; or, while
 * nothing is shown there, the app's mark and one line.
 */
@SuppressLint("ViewConstructor")
class ExternalPictureView(
    context: Context,
    owner: ComponentActivity,
    private val onSurface: (Surface?) -> Unit,
) : FrameLayout(context) {
    private val surfaceView = SurfaceView(context)
    private val cursorView = ImageView(context)
    private val idle = ComposeView(context)
    private var pictureW = 0
    private var pictureH = 0
    private var pointerX = 0.5f
    private var pointerY = 0.5f
    private var hotX = 0f
    private var hotY = 0f
    private var cursorW = 0f
    private var cursorH = 0f

    /** Where the picture is shown, black around it. */
    val spot = Spot(android.graphics.Color.BLACK)

    /**
     * The picture goes through the presenter (it is shown at another size):
     * the surface covers the view, and the presenter places it. Otherwise
     * the surface is laid out on the picture, and the decoder draws onto it.
     */
    private var sharp = false
        set(value) {
            if (field == value) return
            field = value
            place()
        }

    /** The surface to decode onto, when it exists. */
    val surface: Surface? get() = surfaceView.holder.surface?.takeIf { it.isValid }

    /** A session's picture is here. */
    var showing = false
        set(value) {
            field = value
            surfaceView.visibility = if (value) View.VISIBLE else View.INVISIBLE
            idle.visibility = if (value) View.GONE else View.VISIBLE
            if (!value) {
                cursorView.visibility = View.GONE
                pictureW = 0
                pictureH = 0
            }
            setBackgroundColor(android.graphics.Color.BLACK)
        }

    init {
        setViewTreeLifecycleOwner(owner)
        setViewTreeViewModelStoreOwner(owner)
        setViewTreeSavedStateRegistryOwner(owner)
        setBackgroundColor(android.graphics.Color.BLACK)
        surfaceView.visibility = View.INVISIBLE
        addView(surfaceView, LayoutParams(1, 1))
        cursorView.visibility = View.GONE
        cursorView.scaleType = ImageView.ScaleType.FIT_XY
        addView(cursorView, LayoutParams(1, 1))
        idle.setContent {
            PaceTheme {
                Column(
                    Modifier
                        .fillMaxSize()
                        .background(Kit.colors.background)
                        .padding(48.dp),
                    verticalArrangement = Arrangement.spacedBy(Kit.s24, Alignment.CenterVertically),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Logo(48.dp)
                    KitText(openWords().externalIdle, Type.body, color = Kit.colors.muted, align = TextAlign.Center)
                }
            }
        }
        addView(idle, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        surfaceView.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) = onSurface(holder.surface)
            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = spot.resized(width, height)
            override fun surfaceDestroyed(holder: SurfaceHolder) = onSurface(null)
        })
        spot.onThrough = { sharp = it }
    }

    fun setPicture(width: Int, height: Int) {
        pictureW = width
        pictureH = height
        place()
    }

    /** The whole picture, as large as fits, centered. */
    private fun pictureRect(): RectF {
        if (pictureW <= 0 || pictureH <= 0 || width <= 0 || height <= 0) return RectF(0f, 0f, width.toFloat(), height.toFloat())
        val scale = min(width.toFloat() / pictureW, height.toFloat() / pictureH)
        val w = pictureW * scale
        val h = pictureH * scale
        val left = (width - w) / 2
        val top = (height - h) / 2
        return RectF(left, top, left + w, top + h)
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        place()
    }

    private fun place() {
        if (width <= 0 || height <= 0) return
        val r = pictureRect()
        val params = surfaceView.layoutParams as LayoutParams
        val w = if (sharp) width else max(1, r.width().roundToInt())
        val h = if (sharp) height else max(1, r.height().roundToInt())
        if (params.width != w || params.height != h) {
            params.width = w
            params.height = h
            surfaceView.layoutParams = params
        }
        sizeSurface()
        surfaceView.translationX = if (sharp) 0f else r.left
        surfaceView.translationY = if (sharp) 0f else r.top
        spot.set(width, height, r, scaled = pictureW > 0 && !oneToOne(r, pictureW.toFloat(), pictureH.toFloat()))
        placeCursor()
    }

    /**
     * Gives the surface the size its layout asks for, now: a request made
     * while this view is being laid out (it just took its size) is lost,
     * as `StreamView.sizePicture` says.
     */
    private fun sizeSurface() {
        val params = surfaceView.layoutParams as LayoutParams
        if (surfaceView.width == params.width && surfaceView.height == params.height) return
        surfaceView.measure(
            MeasureSpec.makeMeasureSpec(params.width, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(params.height, MeasureSpec.EXACTLY),
        )
        surfaceView.layout(0, 0, params.width, params.height)
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        super.onLayout(changed, left, top, right, bottom)
        sizeSurface()
    }

    /** The picture carries the computer's own pointer: this draws none. */
    var pointerInPicture = false
        set(on) {
            field = on
            cursorView.alpha = if (on) 0f else 1f
        }

    fun setCursor(cursor: CursorImage) {
        val bitmap = cursor.toBitmap() ?: return
        cursorView.setImageBitmap(bitmap)
        cursorW = cursor.width.toFloat()
        cursorH = cursor.height.toFloat()
        hotX = cursor.hotX.toFloat()
        hotY = cursor.hotY.toFloat()
        if (showing) cursorView.visibility = View.VISIBLE
        placeCursor()
    }

    fun movePointer(x: Float, y: Float) {
        pointerX = x
        pointerY = y
        placeCursor()
    }

    private fun placeCursor() {
        if (cursorView.visibility != View.VISIBLE || pictureW <= 0) return
        val r = pictureRect()
        val scale = r.width() / pictureW
        val params = cursorView.layoutParams as LayoutParams
        val w = max(1, (cursorW * scale).roundToInt())
        val h = max(1, (cursorH * scale).roundToInt())
        if (params.width != w || params.height != h) {
            params.width = w
            params.height = h
            cursorView.layoutParams = params
        }
        cursorView.translationX = r.left + pointerX * r.width() - hotX * scale
        cursorView.translationY = r.top + pointerY * r.height() - hotY * scale
    }
}
