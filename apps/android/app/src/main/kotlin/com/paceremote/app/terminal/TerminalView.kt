package com.paceremote.app.terminal

import android.annotation.SuppressLint
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Typeface
import android.view.ActionMode
import android.view.Choreographer
import android.view.GestureDetector
import android.view.KeyEvent
import android.view.Menu
import android.view.MenuItem
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.widget.FrameLayout
import androidx.compose.ui.graphics.toArgb
import androidx.core.content.res.ResourcesCompat
import com.paceremote.app.Appearance
import com.paceremote.app.Prefs
import com.paceremote.app.R
import com.paceremote.app.Tokens
import com.paceremote.app.copyToClipboard
import com.paceremote.app.session.Keyboard
import com.paceremote.app.session.KeyboardView
import com.paceremote.app.session.TerminalSink
import uniffi.pace_client.CursorKind
import uniffi.pace_client.SelectBy
import uniffi.pace_client.TerminalGrid
import uniffi.pace_client.TerminalSession
import uniffi.pace_client.TextRun
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.roundToInt

/**
 * The terminal's grid on screen (brand/README.md, "Terminal and File
 * List", "The grid"): each cell one advance of Martian Mono Narrow wide
 * and one Terminal line tall, bold in Medium, lines and blocks drawn as
 * shapes so they join, the cursor a steady block. What each cell holds and
 * its colors come from the Rust core (`TerminalSession.screen`), which the
 * desktop app shares; this only draws it.
 */
class TerminalCanvas(context: Context) : View(context) {
    var screen: TerminalGrid? = null
        set(value) {
            field = value
            invalidate()
        }

    /** The keyboard is this terminal's: a solid cursor, else a hollow one. */
    var hasKeyboard = false
        set(value) {
            if (field != value) {
                field = value
                invalidate()
            }
        }
    private val density = resources.displayMetrics.density
    private val regularFace = ResourcesCompat.getFont(context, R.font.martian_mono_narrow_regular) ?: Typeface.MONOSPACE
    private val boldFace = ResourcesCompat.getFont(context, R.font.martian_mono_narrow_medium) ?: Typeface.MONOSPACE
    private val text = Paint(Paint.ANTI_ALIAS_FLAG or Paint.SUBPIXEL_TEXT_FLAG)
    private val fill = Paint()
    private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE }

    /** A cell's size in pixels. */
    var cellW = 7f
        private set
    var cellH = 16f
        private set
    private var baseline = 12f

    /**
     * The font size, in scale-independent pixels: the kit's Terminal style
     * is 12 on a 16 line; a pinch changes it, and the app remembers it.
     */
    var fontSize = 12f
        set(value) {
            field = value
            measure()
        }

    init {
        measure()
    }

    private fun measure() {
        val px = fontSize * resources.displayMetrics.scaledDensity
        text.textSize = px
        text.typeface = regularFace
        cellW = text.measureText("M")
        // The kit's line: 16 for 12, in proportion, on whole pixels.
        cellH = (px * 16 / 12).roundToInt().toFloat()
        val metrics = text.fontMetrics
        baseline = (cellH - (metrics.descent - metrics.ascent)) / 2 - metrics.ascent
        invalidate()
    }

    /** The cell under a point, clamped to the grid. */
    fun cellAt(x: Float, y: Float): Pair<Int, Int> {
        val cols = screen?.cols?.toInt() ?: 1
        val rows = screen?.rows?.toInt() ?: 1
        return (x / cellW).toInt().coerceIn(0, cols - 1) to (y / cellH).toInt().coerceIn(0, rows - 1)
    }

    private fun color(rgb: UInt, alpha: Int = 255): Int = (alpha shl 24) or (rgb.toInt() and 0xFFFFFF)

    override fun onDraw(canvas: Canvas) {
        val screen = screen
        canvas.drawColor(if (screen != null) color(screen.background) else (if (Appearance.darkNow(context)) Tokens.Terminal.Dark.background else Tokens.Terminal.Light.background).toInt())
        if (screen == null) return
        val last = min(screen.rows.toInt(), screen.lines.size) - 1
        for (row in 0..last) {
            val line = screen.lines[row]
            val y = row * cellH
            for (span in line.backgrounds) {
                fill.color = color(span.color)
                canvas.drawRect(snapped(span.col.toInt() * cellW, y, (span.col.toInt() + span.cells.toInt()) * cellW, y + cellH), fill)
            }
            for (run in line.runs) draw(canvas, run, y)
        }
        drawCursor(canvas, screen)
    }

    private val box = RectF()

    private fun snapped(x0: Float, y0: Float, x1: Float, y1: Float): RectF {
        val l = Math.round(x0).toFloat()
        val t = Math.round(y0).toFloat()
        box.set(l, t, max(Math.round(x1).toFloat(), l + 1), max(Math.round(y1).toFloat(), t + 1))
        return box
    }

    private fun draw(canvas: Canvas, run: TextRun, y: Float) {
        val x = run.col.toInt() * cellW
        val w = run.cells.toInt() * cellW
        val fg = color(run.color)
        if (run.shape && run.text.isNotEmpty() && shape(canvas, run.text.codePointAt(0), run.arms, x, y, w, fg)) return
        text.typeface = if (run.bold) boldFace else regularFace
        text.color = fg
        if (run.text.isNotBlank()) {
            // One character in its cells (a wide one in two): centered
            // there, so a symbol from a fallback font stays in its place.
            val single = run.text.codePointCount(0, run.text.length) == 1 && run.text[0].code > 127
            if (single) {
                canvas.drawText(run.text, x + (w - text.measureText(run.text)) / 2, y + baseline, text)
            } else if (run.text.all { it.code < 128 }) {
                canvas.drawText(run.text, x, y + baseline, text)
            } else {
                // Each character on its own cell: a fallback font's
                // advance never moves the ones after it.
                var at = x
                var i = 0
                while (i < run.text.length) {
                    val n = Character.charCount(run.text.codePointAt(i))
                    canvas.drawText(run.text, i, i + n, at, y + baseline, text)
                    at += cellW
                    i += n
                }
            }
        }
        fill.color = fg
        if (run.underline) canvas.drawRect(snapped(x, y + cellH - 2 * density, x + w, y + cellH - density), fill)
        if (run.strike) canvas.drawRect(snapped(x, y + cellH / 2, x + w, y + cellH / 2 + density), fill)
    }

    private fun drawCursor(canvas: Canvas, screen: TerminalGrid) {
        if (screen.cursorRow < 0 || screen.cursorRow >= screen.lines.size || screen.cursorCol < 0 || screen.cursor == CursorKind.HIDDEN) return
        val x = screen.cursorCol * cellW
        val y = screen.cursorRow * cellH
        val c = color(screen.cursorColor)
        fill.color = c
        if (!hasKeyboard) {
            stroke.color = c
            stroke.strokeWidth = density
            val r = snapped(x, y, x + cellW, y + cellH)
            canvas.drawRect(r.left + density / 2, r.top + density / 2, r.right - density / 2, r.bottom - density / 2, stroke)
            return
        }
        when (screen.cursor) {
            CursorKind.BAR -> canvas.drawRect(snapped(x, y, x + 2 * density, y + cellH), fill)
            CursorKind.UNDERLINE -> canvas.drawRect(snapped(x, y + cellH - 2 * density, x + cellW, y + cellH), fill)
            else -> {
                canvas.drawRect(snapped(x, y, x + cellW, y + cellH), fill)
                // The character under the block, in the ground's color.
                val col = screen.cursorCol
                val run = screen.lines[screen.cursorRow].runs.firstOrNull {
                    !it.shape && it.col.toInt() <= col && col < it.col.toInt() + max(it.cells.toInt(), it.text.length)
                } ?: return
                val i = col - run.col.toInt()
                if (i < run.text.length) {
                    text.typeface = if (run.bold) boldFace else regularFace
                    text.color = color(screen.background)
                    canvas.drawText(run.text, i, i + 1, x, y + baseline, text)
                }
            }
        }
    }

    // MARK: Shapes

    /**
     * Draws a character a terminal draws better than a font: blocks,
     * quadrants, Powerline's separators, rounded corners and every line
     * drawing from its arms, filling its cell so neighbors meet. False for
     * one it leaves to the font (Braille).
     */
    private fun shape(canvas: Canvas, code: Int, arms: ByteArray, x: Float, y: Float, w: Float, fg: Int): Boolean {
        val h = cellH
        val one = max(1f, density.roundToInt().toFloat())
        fun fill(x0: Float, y0: Float, x1: Float, y1: Float) = canvas.drawRect(snapped(x0, y0, x1, y1), fill)
        fun polygon(solid: Boolean, vararg points: Pair<Float, Float>) {
            val path = Path()
            points.forEachIndexed { i, (fx, fy) ->
                if (i == 0) path.moveTo(x + fx * w, y + fy * h) else path.lineTo(x + fx * w, y + fy * h)
            }
            if (solid) {
                path.close()
                fill.isAntiAlias = true
                canvas.drawPath(path, fill)
                fill.isAntiAlias = false
            } else {
                stroke.color = fg
                stroke.strokeWidth = one
                canvas.drawPath(path, stroke)
            }
        }
        fill.color = fg
        when (code) {
            in 0x2580..0x2595 -> {
                var x0 = 0f
                var y0 = 0f
                var x1 = 1f
                var y1 = 1f
                var alpha = 255
                when (code) {
                    0x2580 -> y1 = 0.5f
                    in 0x2581..0x2588 -> y0 = 1 - (code - 0x2580) / 8f
                    in 0x2589..0x258F -> x1 = (0x2590 - code) / 8f
                    0x2590 -> x0 = 0.5f
                    0x2591 -> alpha = 64
                    0x2592 -> alpha = 128
                    0x2593 -> alpha = 191
                    0x2594 -> y1 = 0.125f
                    else -> x0 = 0.875f
                }
                fill.color = (fg and 0xFFFFFF) or (alpha shl 24)
                fill(x + x0 * w, y + y0 * h, x + x1 * w, y + y1 * h)
                return true
            }
            in 0x2596..0x259F -> {
                val q = when (code) {
                    0x2596 -> booleanArrayOf(false, false, true, false)
                    0x2597 -> booleanArrayOf(false, false, false, true)
                    0x2598 -> booleanArrayOf(true, false, false, false)
                    0x2599 -> booleanArrayOf(true, false, true, true)
                    0x259A -> booleanArrayOf(true, false, false, true)
                    0x259B -> booleanArrayOf(true, true, true, false)
                    0x259C -> booleanArrayOf(true, true, false, true)
                    0x259D -> booleanArrayOf(false, true, false, false)
                    0x259E -> booleanArrayOf(false, true, true, false)
                    else -> booleanArrayOf(false, true, true, true)
                }
                for ((i, on) in q.withIndex()) {
                    if (!on) continue
                    val xa = if (i % 2 == 0) x else x + w / 2
                    val ya = if (i < 2) y else y + h / 2
                    fill(xa, ya, xa + w / 2, ya + h / 2)
                }
                return true
            }
            0xE0B0 -> polygon(true, 0f to 0f, 1f to 0.5f, 0f to 1f)
            0xE0B2 -> polygon(true, 1f to 0f, 1f to 1f, 0f to 0.5f)
            0xE0B1 -> polygon(false, 0f to 0f, 1f to 0.5f, 0f to 1f)
            0xE0B3 -> polygon(false, 1f to 0f, 0f to 0.5f, 1f to 1f)
            0xE0B8 -> polygon(true, 0f to 0f, 1f to 1f, 0f to 1f)
            0xE0BA -> polygon(true, 1f to 0f, 1f to 1f, 0f to 1f)
            0xE0BC -> polygon(true, 0f to 0f, 1f to 0f, 0f to 1f)
            0xE0BE -> polygon(true, 0f to 0f, 1f to 0f, 1f to 1f)
            0x2571 -> polygon(false, 1f to 0f, 0f to 1f)
            0x2572 -> polygon(false, 0f to 0f, 1f to 1f)
            0x2573 -> {
                polygon(false, 1f to 0f, 0f to 1f)
                polygon(false, 0f to 0f, 1f to 1f)
            }
            in 0x256D..0x2570 -> {
                // A quarter circle between two light arms.
                val sx = if (code == 0x256D || code == 0x2570) 1f else -1f
                val sy = if (code == 0x256D || code == 0x256E) 1f else -1f
                val cx = x + w / 2
                val cy = y + h / 2
                val rad = min(w, h) / 2
                val path = Path().apply {
                    moveTo(cx, if (sy > 0) y + h else y)
                    lineTo(cx, cy + sy * rad)
                    quadTo(cx, cy, cx + sx * rad, cy)
                    lineTo(if (sx > 0) x + w else x, cy)
                }
                stroke.color = fg
                stroke.strokeWidth = one
                canvas.drawPath(path, stroke)
            }
            else -> {
                if (arms.size != 5) return false
                boxLines(arms, x, y, w, h, one, ::fill)
            }
        }
        return true
    }

    /**
     * A line-drawing character from its arms (left, right, up, down; 1
     * light, 2 heavy, 3 double), as the desktop app draws it.
     */
    private fun boxLines(arms: ByteArray, x: Float, y: Float, w: Float, h: Float, one: Float, fill: (Float, Float, Float, Float) -> Unit) {
        val left = arms[0].toInt()
        val right = arms[1].toInt()
        val up = arms[2].toInt()
        val down = arms[3].toInt()
        val dashes = arms[4].toInt()
        val cx = x + w / 2
        val cy = y + h / 2
        fun width(a: Int) = if (a == 2) one * 2 else one
        if (dashes > 1) {
            if (left > 0) {
                val t = width(left)
                val step = w / dashes
                for (i in 0 until dashes) fill(x + step * i, cy - t / 2, x + step * i + step * 0.6f, cy + t / 2)
            } else {
                val t = width(up)
                val step = h / dashes
                for (i in 0 until dashes) fill(cx - t / 2, y + step * i, cx + t / 2, y + step * i + step * 0.6f)
            }
            return
        }
        val g = one * 2
        val t = one / 2
        val half = listOf(left, right, up, down).maxOf { if (it == 3) 0f else width(it) } / 2
        val acrossV = up == 3 || down == 3
        val acrossH = left == 3 || right == 3
        if (left == 1 || left == 2) fill(x, cy - width(left) / 2, if (acrossV && right == 0) cx - g + t else cx + half, cy + width(left) / 2)
        if (right == 1 || right == 2) fill(if (acrossV && left == 0) cx + g - t else cx - half, cy - width(right) / 2, x + w, cy + width(right) / 2)
        if (up == 1 || up == 2) fill(cx - width(up) / 2, y, cx + width(up) / 2, if (acrossH && down == 0) cy - g + t else cy + half)
        if (down == 1 || down == 2) fill(cx - width(down) / 2, if (acrossH && up == 0) cy + g - t else cy - half, cx + width(down) / 2, y + h)
        fun side(there: Int) = if (there == 3) -g else if (there == 0) g else 0f
        if (left == 3) {
            fill(x, cy - g - t, cx + side(up) + t, cy - g + t)
            fill(x, cy + g - t, cx + side(down) + t, cy + g + t)
        }
        if (right == 3) {
            fill(cx - side(up) - t, cy - g - t, x + w, cy - g + t)
            fill(cx - side(down) - t, cy + g - t, x + w, cy + g + t)
        }
        if (up == 3) {
            fill(cx - g - t, y, cx - g + t, cy + side(left) + t)
            fill(cx + g - t, y, cx + g + t, cy + side(right) + t)
        }
        if (down == 3) {
            fill(cx - g - t, cy - side(left) - t, cx - g + t, y + h)
            fill(cx + g - t, cy - side(right) - t, cx + g + t, y + h)
        }
    }

    class Grid(val cols: Int, val rows: Int, val cellW: Int, val cellH: Int)

    companion object {
        const val SIZE_KEY = "terminal.fontSize"

        fun savedSize(context: Context): Float = Prefs.of(context).getFloat(SIZE_KEY, 12f).takeIf { it >= 8f } ?: 12f

        /**
         * The grid a terminal screen will have in the app's window now,
         * before it is laid out: the window's width, and its height less
         * the tabs and about a keyboard.
         */
        fun guessGrid(context: Context): Grid {
            val probe = TerminalCanvas(context)
            probe.fontSize = savedSize(context)
            val metrics = context.resources.displayMetrics
            val width = metrics.widthPixels - 8 * metrics.density
            val height = max(metrics.heightPixels - (52 + 380) * metrics.density, probe.cellH * 6)
            return Grid(
                max(2, (width / probe.cellW).toInt()), max(1, (height / probe.cellH).toInt()),
                probe.cellW.roundToInt(), probe.cellH.roundToInt(),
            )
        }
    }
}

/**
 * A terminal on screen: the grid, the keyboard (the Terminal Keyboard and
 * the key row, as in a session), and touch.
 *
 * - A tap raises the keyboard; in a program that reads the mouse (htop,
 *   vim with `mouse=a`) it is also a click there.
 * - One finger dragged up or down scrolls back through the scrollback, or
 *   in a full-screen program sends it the wheel.
 * - Touch and hold selects a word; moving the finger extends it; lifting
 *   offers Copy, Select All and Paste.
 * - Pinch changes the text's size, which the app remembers; the grid
 *   reflows to the new width.
 */
@SuppressLint("ViewConstructor", "ClickableViewAccessibility")
class TerminalHostView(context: Context) : FrameLayout(context) {
    val canvas = TerminalCanvas(context)
    val keyboardView = KeyboardView(context)
    val keyboard = Keyboard()
    var session: TerminalSession? = null
        set(value) {
            field = value
            keyboard.sink = { value?.let { TerminalSink(it) } }
            told = null
            requestLayout()
        }

    /** The keyboard came to this terminal, or left it. */
    var onFocus: ((Boolean) -> Unit)? = null

    /** The grid's size the session was last told. */
    private var told: Pair<Int, Int>? = null
    private var scrollCarry = 0f
    private var velocity = 0f
    private var gliding = false
    private var selecting = false
    private var holding = false
    private var pinchStart = 12f
    private var mode: ActionMode? = null
    // The kit's Terminal tab: 12 around the grid.
    /** Around the grid: 4 on a phone, where every column counts, 12 on a tablet. */
    private val pad = ((if (resources.configuration.smallestScreenWidthDp < 600) 4 else 12) * resources.displayMetrics.density).roundToInt()

    private val gestures = GestureDetector(context, object : GestureDetector.SimpleOnGestureListener() {
        override fun onDown(e: MotionEvent): Boolean {
            gliding = false
            scrollCarry = 0f
            return true
        }

        override fun onSingleTapUp(e: MotionEvent): Boolean {
            if (selecting) {
                session?.clearSelection()
                mode?.finish()
                return true
            }
            val (col, row) = canvas.cellAt(e.x - pad, e.y - pad)
            session?.click(col.toUShort(), row.toUShort())
            focus()
            return true
        }

        override fun onScroll(e1: MotionEvent?, e2: MotionEvent, dx: Float, dy: Float): Boolean {
            if (holding) return true
            scroll(-dy)
            return true
        }

        override fun onFling(e1: MotionEvent?, e2: MotionEvent, vx: Float, vy: Float): Boolean {
            if (holding || abs(vy) < 300 * resources.displayMetrics.density) return false
            velocity = vy
            startMomentum()
            return true
        }

        override fun onLongPress(e: MotionEvent) {
            val (col, row) = canvas.cellAt(e.x - pad, e.y - pad)
            com.paceremote.app.Haptics.selection(this@TerminalHostView)
            holding = true
            session?.selectAt(col.toUShort(), row.toUShort(), SelectBy.WORD)
        }
    })

    private val pinch = ScaleGestureDetector(context, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
        override fun onScaleBegin(detector: ScaleGestureDetector): Boolean {
            pinchStart = canvas.fontSize
            return true
        }

        override fun onScale(detector: ScaleGestureDetector): Boolean {
            pinchStart *= detector.scaleFactor
            val size = (Math.round(pinchStart * 2) / 2f).coerceIn(8f, 24f)
            if (size != canvas.fontSize) {
                canvas.fontSize = size
                TerminalPrefs.setFontSize(context, size)
                requestLayout()
            }
            return true
        }
    })

    init {
        clipChildren = true
        addView(canvas)
        keyboard.terminal = true
        keyboardView.keyboard = keyboard
        keyboardView.alpha = 0f
        addView(keyboardView, LayoutParams(1, 1))
        // A hardware keyboard's Ctrl+Shift+C and Ctrl+Shift+V, as in a
        // desktop's terminal; everything else goes to the shell.
        keyboardView.onHardwareKey = { event -> shortcut(event) }
        keyboardView.setOnFocusChangeListener { _, has ->
            canvas.hasKeyboard = has
            onFocus?.invoke(has)
        }
        canvas.fontSize = TerminalCanvas.savedSize(context)
        contentDescription = "Terminal"
    }

    /** Settings changed the text size. */
    fun setFontSize(size: Float) {
        if (size == canvas.fontSize) return
        canvas.fontSize = size
        requestLayout()
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        val w = right - left - 2 * pad
        val h = bottom - top - 2 * pad
        val cols = max(2, (w / canvas.cellW).toInt())
        val rows = max(1, (h / canvas.cellH).toInt())
        canvas.layout(pad, pad, pad + (cols * canvas.cellW).roundToInt(), pad + (rows * canvas.cellH).roundToInt())
        keyboardView.layout(0, 0, 1, 1)
        val size = cols to rows
        val session = session
        if (session != null && w > 0 && h > 0 && told != size) {
            told = size
            session.resize(cols.toUShort(), rows.toUShort(), canvas.cellW.roundToInt().toUShort(), canvas.cellH.roundToInt().toUShort())
        }
    }

    fun redraw() {
        val session = session ?: return
        val screen = session.screen()
        canvas.screen = screen
        setBackgroundColor((0xFF shl 24) or (screen.background.toInt() and 0xFFFFFF))
        selecting = screen.selecting
    }

    fun focus() {
        canvas.hasKeyboard = true
        // Under a laptop's deck the deck's keys type here: the phone's own
        // keyboard would cover them. The field keeps the focus, for a
        // hardware keyboard's keys.
        if (onDeck) {
            keyboardView.requestFocus()
            keyboardView.hide()
            return
        }
        keyboardView.show()
    }

    /** A foldable stood up like a laptop types here with the deck's keys (`TerminalDeck`). */
    var onDeck = false
        set(value) {
            if (field == value) return
            field = value
            if (value) {
                keyboardView.hide()
                canvas.hasKeyboard = true
            } else if (isAttachedToWindow) {
                focus()
            }
        }

    /** The surface whose drags scroll this terminal too: the deck's trackpad. */
    private var scrollSurface: java.lang.ref.WeakReference<View>? = null

    /** Makes drags on `surface` scroll the scrollback, as drags on the text do. */
    @SuppressLint("ClickableViewAccessibility")
    fun scrolls(surface: View) {
        if (scrollSurface?.get() === surface) return
        scrollSurface = java.lang.ref.WeakReference(surface)
        val detector = GestureDetector(context, object : GestureDetector.SimpleOnGestureListener() {
            override fun onDown(e: MotionEvent): Boolean {
                gliding = false
                scrollCarry = 0f
                return true
            }

            override fun onScroll(e1: MotionEvent?, e2: MotionEvent, dx: Float, dy: Float): Boolean {
                scroll(-dy)
                return true
            }

            override fun onFling(e1: MotionEvent?, e2: MotionEvent, vx: Float, vy: Float): Boolean {
                if (abs(vy) < 300 * resources.displayMetrics.density) return false
                velocity = vy
                startMomentum()
                return true
            }
        })
        surface.setOnTouchListener { view, event ->
            view.isPressed = event.actionMasked == MotionEvent.ACTION_DOWN || event.actionMasked == MotionEvent.ACTION_MOVE
            detector.onTouchEvent(event)
            true
        }
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        pinch.onTouchEvent(event)
        if (!pinch.isInProgress) gestures.onTouchEvent(event)
        when (event.actionMasked) {
            MotionEvent.ACTION_MOVE -> if (holding) {
                val (col, row) = canvas.cellAt(event.x - pad, event.y - pad)
                session?.selectTo(col.toUShort(), row.toUShort())
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> if (holding) {
                holding = false
                showMenu()
            }
        }
        return true
    }

    private fun scroll(by: Float) {
        scrollCarry += by
        val lines = (scrollCarry / canvas.cellH).toInt()
        if (lines != 0) {
            scrollCarry -= lines * canvas.cellH
            session?.scroll(lines)
        }
    }

    /** A flick keeps scrolling, slowing as a list does. */
    private fun startMomentum() {
        if (gliding) return
        gliding = true
        var last = System.nanoTime()
        Choreographer.getInstance().postFrameCallback(object : Choreographer.FrameCallback {
            override fun doFrame(now: Long) {
                if (!gliding) return
                val dt = (now - last) / 1e9f
                last = now
                scroll(velocity * dt)
                velocity *= 0.12f.pow(dt)
                if (abs(velocity) < 40 * resources.displayMetrics.density) {
                    gliding = false
                } else {
                    Choreographer.getInstance().postFrameCallback(this)
                }
            }
        })
    }

    /** Copy, Select All and Paste, floating by the selection. */
    private fun showMenu() {
        mode?.finish()
        mode = startActionMode(object : ActionMode.Callback2() {
            override fun onCreateActionMode(mode: ActionMode, menu: Menu): Boolean {
                val w = uniffi.pace_client.terminalWords("")
                if (session?.selectedText() != null) menu.add(0, 1, 0, w.copy)
                menu.add(0, 2, 1, w.selectAll)
                val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                if (clipboard.hasPrimaryClip()) menu.add(0, 3, 2, w.paste)
                return true
            }

            override fun onPrepareActionMode(mode: ActionMode, menu: Menu) = false

            override fun onActionItemClicked(mode: ActionMode, item: MenuItem): Boolean {
                when (item.itemId) {
                    1 -> {
                        copySelection()
                        session?.clearSelection()
                        mode.finish()
                    }
                    2 -> session?.selectAll()
                    3 -> {
                        session?.clearSelection()
                        pasteClipboard()
                        mode.finish()
                    }
                }
                return true
            }

            override fun onDestroyActionMode(mode: ActionMode) {
                this@TerminalHostView.mode = null
            }

            override fun onGetContentRect(mode: ActionMode, view: View, outRect: android.graphics.Rect) {
                outRect.set(width / 2, pad, width / 2, pad + canvas.cellH.roundToInt() * 2)
            }
        }, ActionMode.TYPE_FLOATING)
    }

    private fun copySelection() {
        session?.selectedText()?.let { copyToClipboard(context, it, "Terminal") }
    }

    /** This device's clipboard, pasted into the shell as a paste. */
    fun pasteClipboard() {
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val text = clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
        if (!text.isNullOrEmpty()) session?.paste(text)
    }

    private fun shortcut(event: KeyEvent): Boolean {
        if (!event.isCtrlPressed || !event.isShiftPressed) return false
        if (event.keyCode != KeyEvent.KEYCODE_C && event.keyCode != KeyEvent.KEYCODE_V) return false
        if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
            if (event.keyCode == KeyEvent.KEYCODE_C) copySelection() else pasteClipboard()
        }
        return true
    }
}
