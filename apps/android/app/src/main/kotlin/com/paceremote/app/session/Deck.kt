package com.paceremote.app.session

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.os.Handler
import android.os.Looper
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.res.ResourcesCompat
import com.paceremote.app.ContinuousDrawable
import com.paceremote.app.Haptics
import com.paceremote.app.Kit
import com.paceremote.app.KitColors
import com.paceremote.app.R
import uniffi.pace_client.DeckAction
import uniffi.pace_client.DeckKey
import uniffi.pace_client.laptopDeck

/**
 * The room under the crease of a foldable stood up like a laptop, as a
 * MacBook's deck: a keyboard and a trackpad centered below it. Where every
 * key goes, and what it sends, is the core's (`laptopDeck`,
 * `Typing.deckPress`); this draws them and reads the fingers. The key in
 * Touch ID's place opens the session's controls, so the picture above has
 * nothing on it.
 */
@Composable
fun Deck(model: SessionModel, modifier: Modifier = Modifier) {
    val kit = Kit.colors
    val density = LocalDensity.current
    // A hardware keyboard puts the deck's keys away and leaves its trackpad.
    val context = LocalContext.current
    val attached = rememberHardwareKeyboard()
    val inset = WindowInsets.navigationBars.getBottom(density) / density.density
    val live = model.heard
    val hostOS = model.hostOS
    // Read here so a latch from anywhere redraws the caps.
    val latched = model.streamView?.keyboard?.latched ?: emptySet()
    AndroidView(
        modifier = modifier,
        factory = { context ->
            DeckView(context, { model.streamView?.keyboard }, { model.barUnfolded = !model.barUnfolded }).also {
                model.stream().addTrackpad(it.pad)
            }
        },
        update = { view -> view.show(hostOS, attached, live, inset, kit, latched) },
    )
}

/**
 * Whether a hardware keyboard is attached, followed as keyboards come and
 * go: the configuration alone does not change on a device that already
 * says it has keys (an emulator with its computer's keyboard).
 */
@Composable
private fun rememberHardwareKeyboard(): Boolean {
    val context = LocalContext.current
    val configuration = LocalConfiguration.current
    var devices by androidx.compose.runtime.remember { androidx.compose.runtime.mutableIntStateOf(0) }
    androidx.compose.runtime.DisposableEffect(context) {
        val input = context.getSystemService(Context.INPUT_SERVICE) as android.hardware.input.InputManager
        val heard = object : android.hardware.input.InputManager.InputDeviceListener {
            override fun onInputDeviceAdded(id: Int) { devices++ }
            override fun onInputDeviceRemoved(id: Int) { devices++ }
            override fun onInputDeviceChanged(id: Int) { devices++ }
        }
        input.registerInputDeviceListener(heard, Handler(Looper.getMainLooper()))
        onDispose { input.unregisterInputDeviceListener(heard) }
    }
    return androidx.compose.runtime.remember(configuration, devices) { hardwareKeyboard(context, configuration) }
}

/**
 * The deck under a terminal on a foldable stood up like a laptop: the same
 * keys, typing into the shell, with no session key (a terminal has no
 * Session Bar); the trackpad scrolls the scrollback, as a laptop's does in
 * a terminal. A hardware keyboard leaves the trackpad. `hostOS` names the
 * keys (Win, Super, Cmd).
 */
@Composable
fun TerminalDeck(tab: com.paceremote.app.terminal.TerminalTab, hostOS: String, live: Boolean, modifier: Modifier = Modifier) {
    val kit = Kit.colors
    val density = LocalDensity.current
    val context = LocalContext.current
    val attached = rememberHardwareKeyboard()
    val inset = WindowInsets.navigationBars.getBottom(density) / density.density
    val latched = tab.view?.keyboard?.latched ?: emptySet()
    androidx.compose.runtime.DisposableEffect(tab, attached) {
        tab.view?.onDeck = !attached
        onDispose { tab.view?.onDeck = false }
    }
    AndroidView(
        modifier = modifier,
        factory = { context ->
            DeckView(context, { tab.view?.keyboard }, null).also {
                it.pad.contentDescription = "Trackpad. Drag to scroll back through what the terminal showed."
            }
        },
        update = { view ->
            tab.view?.let { it.onDeck = !attached; it.scrolls(view.pad) }
            view.show(hostOS, attached, live, inset, kit, latched)
        },
    )
}

/**
 * The deck drawn on its own, at a foldable's deck size, for the component
 * gallery: its keys press nothing and its trackpad moves nothing.
 * `sessionKey`: under a computer's screen, or under a terminal.
 */
@Composable
fun DeckPreview(hostOS: String, sessionKey: Boolean, modifier: Modifier = Modifier) {
    val kit = Kit.colors
    AndroidView(
        modifier = modifier,
        factory = { context -> DeckView(context, { null }, if (sessionKey) ({}) else null) },
        update = { view -> view.show(hostOS, false, true, 0f, kit, emptySet()) },
    )
}

/**
 * The keyboard and the trackpad. One view reads every finger on the keys,
 * so fast typing rolls from key to key and a modifier can be held while
 * another key is pressed, as on a real keyboard.
 */
@SuppressLint("ViewConstructor", "ClickableViewAccessibility")
private class DeckView(
    context: Context,
    /** The keyboard the keys type into: the session's or the terminal's. */
    private val field: () -> Keyboard?,
    /** What the key in Touch ID's place does; no such key when null. */
    private val sessionKey: (() -> Unit)?,
) : ViewGroup(context) {
    val pad = View(context)
    private var keys = listOf<DeckKey>()
    private var frames = listOf<RectF>()
    private var hostOS = ""
    private var attached = false
    private var live = false
    private var inset = 0f
    private var kit: KitColors? = null
    private var latched = setOf<Int>()
    private var laidOut: List<Any>? = null
    private val density = resources.displayMetrics.density

    /** A finger on a key. */
    private class Hold(
        val index: Int,
        /** The keys latched when it came down, for a key that repeats. */
        val latched: Set<Int>,
    ) {
        var repeated = false

        /** A modifier held while another key was pressed: lifting it lets go, rather than leaving it latched. */
        var chorded = false
    }

    private val holds = mutableMapOf<Int, Hold>()
    private var repeating: Int? = null
    private val timer = Handler(Looper.getMainLooper())
    private var repeat: Runnable? = null

    private val fill = Paint(Paint.ANTI_ALIAS_FLAG)
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply { textAlign = Paint.Align.CENTER }
    private val face = ResourcesCompat.getFont(context, R.font.host_grotesk_medium) ?: Typeface.DEFAULT

    private val keyboard: Keyboard? get() = field()

    /** Each key for TalkBack, as VoiceOver has them on iOS: named, and pressed by a double tap. */
    private val reader = object : androidx.customview.widget.ExploreByTouchHelper(this) {
        override fun getVirtualViewAt(x: Float, y: Float): Int = keyAt(x, y) ?: INVALID_ID

        override fun getVisibleVirtualViews(ids: MutableList<Int>) {
            ids.addAll(keys.indices)
        }

        @Suppress("DEPRECATION")
        override fun onPopulateNodeForVirtualView(id: Int, node: androidx.core.view.accessibility.AccessibilityNodeInfoCompat) {
            val key = keys.getOrNull(id)
            val frame = frames.getOrNull(id)
            node.contentDescription = key?.spoken ?: ""
            node.className = "android.widget.Button"
            node.setBoundsInParent(frame?.let { android.graphics.Rect(it.left.toInt(), it.top.toInt(), it.right.toInt(), it.bottom.toInt()) } ?: android.graphics.Rect())
            node.addAction(androidx.core.view.accessibility.AccessibilityNodeInfoCompat.AccessibilityActionCompat.ACTION_CLICK)
            val lit = key?.lights?.toInt()?.let { it in (keyboard?.latched ?: latched) } ?: false
            node.stateDescription = if (lit) "Latched" else null
        }

        override fun onPerformActionForVirtualView(id: Int, action: Int, arguments: android.os.Bundle?): Boolean {
            if (action != androidx.core.view.accessibility.AccessibilityNodeInfoCompat.ACTION_CLICK || id !in keys.indices) return false
            if (actsOnTouch(id)) send(id) else fire(id, null)
            invalidateVirtualView(id)
            invalidate()
            return true
        }
    }

    override fun dispatchHoverEvent(event: MotionEvent): Boolean = reader.dispatchHoverEvent(event) || super.dispatchHoverEvent(event)

    init {
        androidx.core.view.ViewCompat.setAccessibilityDelegate(this, reader)
        setWillNotDraw(false)
        addView(pad)
        pad.contentDescription = "Trackpad"
        // The pad lights under a finger; its own listener reads the touch.
        isMotionEventSplittingEnabled = true
    }

    fun show(hostOS: String, attached: Boolean, live: Boolean, inset: Float, kit: KitColors, latched: Set<Int>) {
        val restyle = kit != this.kit || live != this.live || latched != this.latched
        this.hostOS = hostOS
        this.attached = attached
        this.live = live
        this.inset = inset
        this.kit = kit
        this.latched = latched
        relayout()
        if (restyle) {
            stylePad()
            invalidate()
        }
    }

    private fun stylePad() {
        val kit = kit ?: return
        pad.background = ContinuousDrawable(kit.surface.toArgb(), kit.borderStrong.toArgb(), Kit.radiusPanel, density)
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        relayout()
    }

    /** Asks the core for the deck when anything it depends on changed. */
    private fun relayout() {
        if (width <= 0 || height <= 0) return
        val now = listOf(width, height, inset, hostOS, attached)
        if (now == laidOut) return
        laidOut = now
        endHolds()
        // The core lays the deck out in density-independent pixels.
        val deck = laptopDeck(hostOS, width / density.toDouble(), height / density.toDouble(), inset.toDouble(), attached, sessionKey != null)
        keys = deck.keys
        frames = deck.keys.map {
            RectF((it.x * density).toFloat(), (it.y * density).toFloat(), ((it.x + it.width) * density).toFloat(), ((it.y + it.height) * density).toFloat())
        }
        val p = deck.trackpad
        pad.layout(
            (p.x * density).toInt(), (p.y * density).toInt(), ((p.x + p.width) * density).toInt(), ((p.y + p.height) * density).toInt(),
        )
        stylePad()
        reader.invalidateRoot()
        invalidate()
    }

    // MARK: Fingers

    private fun keyAt(x: Float, y: Float): Int? {
        // The gaps between keys belong to the nearest one.
        val slack = 2 * density
        return frames.indexOfFirst { x >= it.left - slack && x <= it.right + slack && y >= it.top - slack && y <= it.bottom + slack }
            .takeIf { it >= 0 }
    }

    private fun isModifier(i: Int) = keys[i].action.let { it is DeckAction.Modifier || it is DeckAction.Function }

    /** Modifiers and Caps Lock act as the finger lands, so a modifier is down before the key it is held for. */
    private fun actsOnTouch(i: Int) = keys[i].action is DeckAction.CapsLock || isModifier(i)

    override fun onTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                val at = event.actionIndex
                val i = keyAt(event.getX(at), event.getY(at)) ?: return true
                val id = event.getPointerId(at)
                holds[id] = Hold(i, keyboard?.latched ?: emptySet())
                if (actsOnTouch(i)) {
                    // A modifier or Caps Lock moved; a plain keystroke does not buzz.
                    Haptics.selection(this)
                    send(i)
                }
                if (keys[i].repeats) startRepeat(id)
                invalidate()
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> {
                val at = event.actionIndex
                val id = event.getPointerId(at)
                val hold = holds.remove(id) ?: return true
                if (repeating == id) stopRepeat()
                val i = hold.index
                val slack = 24 * density
                val frame = frames[i]
                val inside = event.getX(at) >= frame.left - slack && event.getX(at) <= frame.right + slack &&
                    event.getY(at) >= frame.top - slack && event.getY(at) <= frame.bottom + slack
                if (isModifier(i)) {
                    val lights = keys[i].lights?.toInt()
                    if (hold.chorded && lights != null && keyboard?.latched?.contains(lights) == true) send(i)
                } else if (!actsOnTouch(i) && !hold.repeated && inside) {
                    fire(i, if (keys[i].repeats) hold.latched else null)
                }
                invalidate()
            }
            MotionEvent.ACTION_CANCEL -> {
                endHolds()
                invalidate()
            }
        }
        return true
    }

    private fun endHolds() {
        stopRepeat()
        holds.clear()
    }

    private fun startRepeat(id: Int) {
        stopRepeat()
        repeating = id
        val again = object : Runnable {
            override fun run() {
                val hold = holds[id] ?: return
                hold.repeated = true
                fire(hold.index, hold.latched)
                timer.postDelayed(this, REPEAT_INTERVAL_MS)
            }
        }
        repeat = again
        timer.postDelayed(again, REPEAT_DELAY_MS)
    }

    private fun stopRepeat() {
        repeat?.let { timer.removeCallbacks(it) }
        repeat = null
        repeating = null
    }

    // MARK: Keys

    /** Tells the core about a key, without touching any held modifier. */
    private fun send(i: Int) {
        keyboard?.deckPress(keys[i].action)
    }

    /**
     * A key that does something: the session's controls, or a press that
     * uses up the latched keys. A modifier still held down is latched
     * again, so Ctrl held through C and then V is two combinations.
     */
    private fun fire(i: Int, holding: Set<Int>?) {
        if (keys[i].action is DeckAction.Session) {
            sessionKey?.invoke()
            return
        }
        val keyboard = keyboard ?: return
        keyboard.deckPress(keys[i].action, holding)
        for (hold in holds.values) {
            if (!isModifier(hold.index)) continue
            hold.chorded = true
            val lights = keys[hold.index].lights?.toInt()
            if (lights != null && lights !in keyboard.latched) keyboard.deckPress(keys[hold.index].action)
        }
    }

    // MARK: Drawing

    /**
     * A key cap (brand/README.md, "Key Cap"): the surface inside one
     * outline, 1 at the top and sides and 2 at the bottom, 4 corner;
     * latched, the accent-soft fill; under a finger, the row hover.
     */
    override fun onDraw(canvas: Canvas) {
        val kit = kit ?: return
        // Its own room and no more: Compose does not clip a view it
        // holds, so a fill of the whole canvas would cover the picture.
        fill.color = kit.background.toArgb()
        canvas.drawRect(0f, 0f, width.toFloat(), height.toFloat(), fill)
        val r = 4 * density
        val now = keyboard?.latched ?: latched
        for ((i, key) in keys.withIndex()) {
            val frame = frames[i]
            val lit = key.lights?.toInt()?.let { it in now } ?: false
            val down = holds.values.any { it.index == i }
            fill.color = kit.borderStrong.toArgb()
            canvas.drawRoundRect(frame, r, r, fill)
            val faceRect = RectF(frame.left + density, frame.top + density, frame.right - density, frame.bottom - 2 * density)
            fill.color = (if (down) kit.rowHover else if (lit) kit.accentSoft else kit.surface).toArgb()
            canvas.drawRoundRect(faceRect, r - density, r - density, fill)
            if (key.action is DeckAction.Session) {
                // The session's key: its lamp.
                fill.color = (if (live) kit.live else kit.warning).toArgb()
                canvas.drawCircle(faceRect.centerX(), faceRect.centerY(), 4 * density, fill)
                continue
            }
            val color = (if (lit) kit.accentText else kit.text).toArgb()
            val shift = key.shiftTitle
            if (shift != null) {
                // Two legends never touch: each at most a third of the
                // face, the shifted one centered at 30% of it, the plain
                // one at 70% (brand/README.md, the laptop deck's exception to 44).
                val h = faceRect.height() / density
                legend(canvas, shift, minOf(SMALL, h * 0.32f), kit.muted.toArgb(), faceRect.centerX(), faceRect.top + faceRect.height() * 0.3f)
                legend(canvas, key.title, minOf(CHARACTER, h * 0.38f), color, faceRect.centerX(), faceRect.top + faceRect.height() * 0.7f)
            } else {
                legend(canvas, key.title, if (key.word) SMALL else CHARACTER, color, faceRect.centerX(), faceRect.centerY())
            }
        }
    }

    /** A cap has a fixed size, so its legends do not grow with the text size. */
    private fun legend(canvas: Canvas, title: String, size: Float, color: Int, cx: Float, cy: Float) {
        if (title.isEmpty()) return
        text.typeface = face
        text.textSize = size * density
        text.color = color
        val metrics = text.fontMetrics
        canvas.drawText(title, cx, cy - (metrics.ascent + metrics.descent) / 2, text)
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        endHolds()
    }

    private companion object {
        const val CHARACTER = 14f
        const val SMALL = 12f
        const val REPEAT_DELAY_MS = 400L
        const val REPEAT_INTERVAL_MS = 50L
    }
}
