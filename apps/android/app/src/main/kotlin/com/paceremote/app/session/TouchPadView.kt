package com.paceremote.app.session

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Typeface
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.widget.FrameLayout
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.core.content.res.ResourcesCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import com.paceremote.app.R
import uniffi.pace_client.PadControl
import uniffi.pace_client.PadControlKind
import uniffi.pace_client.PadEdit
import uniffi.pace_client.PadFold
import uniffi.pace_client.PadLive
import uniffi.pace_client.RawTouch
import uniffi.pace_client.TouchGamepad
import uniffi.pace_client.TouchPhase

/**
 * A controller drawn over the picture, for playing without one
 * (`pace-client`'s `touch_pad.rs` says where each control goes and what it
 * sends). It draws over the stream view and takes no touch itself: each
 * control has a [Zone], a small view of its own beside the stream view in
 * the same `FrameLayout`. A layout hands a new finger to a child already
 * holding one if the finger is inside it, so one view over the whole
 * picture would swallow every finger after the first. With a zone per
 * control, a finger on a control is the pad's, every other finger stays on
 * the picture, and a finger on the pad never reaches the picture's
 * gestures.
 */
@SuppressLint("ViewConstructor")
class TouchPadView(context: Context, val pad: TouchGamepad) : View(context) {
    private val density = resources.displayMetrics.density
    private var controls: List<PadControl> = emptyList()
    private var live: PadLive? = null
    private val zones = ArrayList<Zone>()
    private val placing = Runnable { placeZones() }
    private val box = RectF()
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.5f * density
    }
    private val words = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.argb(235, 255, 255, 255)
        textAlign = Paint.Align.CENTER
        typeface = runCatching { ResourcesCompat.getFont(context, R.font.host_grotesk_semi_bold) }.getOrNull()
            ?: Typeface.DEFAULT_BOLD
    }

    private val houseShape = Path()
    private val houseLine = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.5f * density
        strokeJoin = Paint.Join.MITER
        color = Color.argb(235, 255, 255, 255)
    }

    init {
        contentDescription = "Touch Controller"
    }

    /** How a foldable is held: each way has a layout of its own. */
    var fold: PadFold = PadFold.NONE
        set(value) {
            if (field != value) {
                field = value
                place()
            }
        }

    /** The backdrop drawn over the picture while the layout is edited. */
    var backdrop: Int = Color.argb(115, 0, 0, 0)

    /**
     * The layout while the person edits it, as the core last gave it; null
     * while the pad plays. While it is set the pad takes every touch and
     * sends the computer nothing.
     */
    var edit by mutableStateOf<PadEdit?>(null)
        private set

    /** The view over everything that takes the fingers while the layout is edited. */
    private var editZone: EditZone? = null

    /** How far the backdrop has faded in, 0 to 1. */
    private var dim = 0f
    private var dimming: android.animation.ValueAnimator? = null

    private fun dimTo(to: Float) {
        dimming?.cancel()
        val reduced = com.paceremote.app.Kit.reducedMotion(context)
        val kind = if (to > 0f) com.paceremote.app.MotionKind.ENTER else com.paceremote.app.MotionKind.LEAVE
        dimming = android.animation.ValueAnimator.ofFloat(dim, to).apply {
            duration = com.paceremote.app.Kit.motionMs(kind, reduced).toLong()
            interpolator = com.paceremote.app.Kit.interpolator
            addUpdateListener {
                dim = it.animatedValue as Float
                invalidate()
            }
            start()
        }
    }

    private fun showEdit(now: PadEdit) {
        edit = now
        controls = now.controls
        invalidate()
    }

    /** Starts editing the layout. */
    fun beginEdit() {
        if (edit != null) return
        live = null
        showEdit(pad.beginEdit())
        dimTo(1f)
        post(placing)
    }

    /** Makes the control picked a step larger or smaller. */
    fun editSize(larger: Boolean) {
        if (edit != null) showEdit(pad.editSize(larger))
    }

    /** Back to the layout the pad comes with, for the way the device is held now. */
    fun resetLayout() {
        if (edit != null) showEdit(pad.resetLayout())
    }

    /** Done editing: the layout is kept, and the pad plays again. */
    fun endEdit() {
        if (edit == null) return
        controls = pad.endEdit()
        edit = null
        dimTo(0f)
        // The pill and the picture find their room among the controls again.
        layouts++
        laidOut?.invoke()
        removeCallbacks(placing)
        post(placing)
        invalidate()
    }

    /** Counts the pad's layouts, so the Session Bar places its pill again after each. */
    var layouts by mutableIntStateOf(0)
        private set

    /**
     * Where the folded Session Bar's pill, `w` by `h` pixels, sits clear of
     * the controls: its top left corner in this view's pixels, or null.
     */
    fun pillSpot(w: Int, h: Int): Offset? =
        pad.pillSpot((w / density).toDouble(), (h / density).toDouble())
            ?.let { Offset((it.x * density).toFloat(), (it.y * density).toFloat()) }

    /**
     * The room a picture of `w` by `h` pixels is fitted in while the pad is
     * up, in this view's pixels: between the controls where it loses
     * nothing there, else null (the whole view).
     */
    fun pictureRoom(w: Float, h: Float): RectF? =
        pad.pictureRoom(w.toDouble(), h.toDouble())?.let {
            RectF(
                (it.x * density).toFloat(), (it.y * density).toFloat(),
                ((it.x + it.width) * density).toFloat(), ((it.y + it.height) * density).toFloat(),
            )
        }

    /** [pictureRoom], one function for the pad's life, as the stream view takes it. */
    val roomFor: (Float, Float) -> RectF? = { w, h -> pictureRoom(w, h) }

    /** Told after a layout that moved the controls: the picture's room may have changed. */
    var laidOut: (() -> Unit)? = null

    private val spot = IntArray(2)

    private fun place() {
        if (width == 0 || height == 0) return
        // The system's bars and cutout only where they reach this view: under
        // a foldable's crease it starts below the status bar. Through
        // androidx, which reads them on every Android the app runs on (the
        // cutout from Android 9, the first to have one).
        val insets = ViewCompat.getRootWindowInsets(this)
            ?.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
        val root = rootView
        getLocationInWindow(spot)
        val left = maxOf(0, (insets?.left ?: 0) - spot[0])
        val top = maxOf(0, (insets?.top ?: 0) - spot[1])
        val right = maxOf(0, spot[0] + width - (root.width - (insets?.right ?: 0)))
        val bottom = maxOf(0, spot[1] + height - (root.height - (insets?.bottom ?: 0)))
        val before = controls
        controls = pad.setSurface(
            (width / density).toDouble(), (height / density).toDouble(),
            (left / density).toDouble(), (top / density).toDouble(),
            (right / density).toDouble(), (bottom / density).toDouble(),
            fold,
        )
        // The device turned mid-edit: the edit goes on in the layout for
        // the way it is held now.
        if (edit != null) edit = pad.editTouches(emptyList())
        if (controls != before) {
            layouts++
            laidOut?.invoke()
        }
        // After this layout pass: a view added during one is not laid out.
        removeCallbacks(placing)
        post(placing)
        invalidate()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) = place()

    override fun onApplyWindowInsets(insets: WindowInsets): WindowInsets {
        place()
        return insets
    }

    /** Puts the pad in `holder`, over what it holds. */
    fun holdIn(holder: ViewGroup) {
        if (parent !== holder) {
            (parent as? ViewGroup)?.removeView(this)
            holder.addView(this, FrameLayout.LayoutParams(-1, -1))
        }
        place()
    }

    /** Takes the pad and its zones out of `holder`, letting go of what they hold. */
    fun leave(holder: ViewGroup) {
        live = pad.releaseAll()
        for (zone in zones) holder.removeView(zone)
        zones.clear()
        editZone?.let(holder::removeView)
        editZone = null
        holder.removeView(this)
    }

    /** One zone a control, under the drawing: the last placed is on top, as `hit` reads them. */
    private fun placeZones() {
        val holder = parent as? ViewGroup ?: return
        // While the layout is edited one view over everything takes every
        // finger: none reaches a control's zone or the picture.
        if (edit != null) {
            val zone = editZone ?: EditZone().also { editZone = it }
            if (zone.parent !== holder) {
                (zone.parent as? ViewGroup)?.removeView(zone)
                holder.addView(zone, FrameLayout.LayoutParams(-1, -1))
            }
            zone.bringToFront()
        } else {
            editZone?.let { (it.parent as? ViewGroup)?.removeView(it) }
            editZone = null
        }
        while (zones.size > controls.size) holder.removeView(zones.removeAt(zones.lastIndex))
        while (zones.size < controls.size) zones += Zone()
        val reach = (REACH_DP * density).toInt()
        for ((zone, control) in zones.zip(controls)) {
            val params = FrameLayout.LayoutParams(
                (control.width * density).toInt() + reach * 2,
                (control.height * density).toInt() + reach * 2,
            ).apply {
                leftMargin = (control.x * density).toInt() - reach
                topMargin = (control.y * density).toInt() - reach
            }
            if (zone.parent !== holder) {
                (zone.parent as? ViewGroup)?.removeView(zone)
                holder.addView(zone, holder.indexOfChild(this), params)
            } else {
                zone.layoutParams = params
            }
        }
    }

    /** The fingers on one control, in the pad's coordinates. */
    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private inner class Zone : View(context) {
        override fun onTouchEvent(event: MotionEvent): Boolean {
            val action = event.actionMasked
            // A corner of the zone, off the control: the finger is the picture's.
            if (action == MotionEvent.ACTION_DOWN &&
                !pad.hit(((event.x + left) / density).toDouble(), ((event.y + top) / density).toDouble())
            ) {
                return false
            }
            val now = pad.touches(raw(event, left, top))
            if (now.tapped) com.paceremote.app.Haptics.selection(this@TouchPadView)
            if (now != live) {
                live = now
                this@TouchPadView.invalidate()
            }
            return true
        }
    }

    /** The event's fingers in the pad's coordinates, from a view at (`dx`, `dy`) in it. */
    private fun raw(event: MotionEvent, dx: Int, dy: Int): List<RawTouch> {
        val action = event.actionMasked
        val index = event.actionIndex
        val touches = ArrayList<RawTouch>(event.pointerCount)
        for (i in 0 until event.pointerCount) {
            val phase = when {
                action == MotionEvent.ACTION_CANCEL -> TouchPhase.CANCELED
                i == index && (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN) -> TouchPhase.DOWN
                i == index && (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP) -> TouchPhase.UP
                else -> TouchPhase.MOVED
            }
            touches += RawTouch(
                event.getPointerId(i).toULong(),
                ((event.getX(i) + dx) / density).toDouble(), ((event.getY(i) + dy) / density).toDouble(), phase,
            )
        }
        return touches
    }

    /** Every finger while the layout is edited: they move and size the controls. */
    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private inner class EditZone : View(context) {
        override fun onTouchEvent(event: MotionEvent): Boolean {
            if (edit == null) return true
            val now = pad.editTouches(raw(event, left, top))
            if (now.picked) com.paceremote.app.Haptics.selection(this@TouchPadView)
            if (now != edit) showEdit(now)
            return true
        }
    }

    override fun onDraw(canvas: Canvas) {
        if (dim > 0f) {
            canvas.drawColor(Color.argb((Color.alpha(backdrop) * dim).toInt(), Color.red(backdrop), Color.green(backdrop), Color.blue(backdrop)))
        }
        val pressed = live?.pressed?.map { it.toUByte() }?.toSet() ?: emptySet<UByte>()
        val picked = edit?.selected
        for (control in controls) {
            val held = control.id in pressed
            fill.color = Color.argb(if (held) 107 else 36, 255, 255, 255)
            line.color = Color.argb(if (held) 217 else 102, 255, 255, 255)
            // The control picked while editing is lit, as a held one is,
            // with a whole line: the accent is too dark for this ground.
            val accented = picked != null && picked == control.id
            if (accented) {
                fill.color = Color.argb(107, 255, 255, 255)
                line.color = Color.WHITE
            }
            box.set(
                (control.x * density).toFloat(), (control.y * density).toFloat(),
                ((control.x + control.width) * density).toFloat(), ((control.y + control.height) * density).toFloat(),
            )
            when (control.kind) {
                PadControlKind.BUTTON -> {
                    canvas.drawOval(box, fill)
                    canvas.drawOval(box, line)
                    label(canvas, control.label)
                }
                PadControlKind.PILL -> {
                    val r = box.height() / 2
                    canvas.drawRoundRect(box, r, r, fill)
                    canvas.drawRoundRect(box, r, r, line)
                    label(canvas, control.label)
                }
                PadControlKind.D_PAD -> dpad(canvas, live?.dpad?.toInt() ?: 0, accented)
                PadControlKind.STICK -> stick(canvas, control)
            }
        }
    }

    private fun label(canvas: Canvas, text: String) {
        words.textSize = minOf(15f * density, box.height() * 0.36f)
        if (text == "\u2302") {
            house(canvas, words.textSize)
            return
        }
        val y = box.centerY() - (words.descent() + words.ascent()) / 2
        canvas.drawText(text, box.centerX(), y, words)
    }

    /**
     * Guide's house, drawn in the controls' line as every Pace Remote app
     * draws it (`crates/pace-viewer/src/touch_pad_view.rs`): the brand's
     * fonts have no character for it.
     */
    private fun house(canvas: Canvas, size: Float) {
        val k = size * 1.1f
        val (cx, cy) = box.centerX() to box.centerY()
        houseShape.rewind()
        HOUSE.forEachIndexed { i, (x, y) ->
            if (i == 0) houseShape.moveTo(cx + x * k, cy + y * k) else houseShape.lineTo(cx + x * k, cy + y * k)
        }
        houseShape.close()
        canvas.drawPath(houseShape, houseLine)
    }

    private fun stick(canvas: Canvas, control: PadControl) {
        canvas.drawOval(box, fill)
        canvas.drawOval(box, line)
        val state = live
        val left = !control.rightStick
        val knobX = (if (left) state?.leftX else state?.rightX)?.toFloat() ?: 0f
        val knobY = (if (left) state?.leftY else state?.rightY)?.toFloat() ?: 0f
        val size = box.width() * 0.42f
        val travel = (box.width() - size) / 2
        fill.color = Color.argb(140, 255, 255, 255)
        canvas.drawCircle(box.centerX() + knobX * travel, box.centerY() + knobY * travel, size / 2, fill)
    }

    private companion object {
        /** Guide's house, in its size from the button's center. */
        val HOUSE = listOf(-0.38f to 0.42f, -0.38f to -0.05f, 0f to -0.42f, 0.38f to -0.05f, 0.38f to 0.42f)

        /** How far around a control a finger still counts, as `touch_pad.rs` has it. */
        const val REACH_DP = 6
    }

    private fun dpad(canvas: Canvas, held: Int, accented: Boolean) {
        val arm = box.width() / 3
        val inset = density
        val radius = 5f * density
        val arms = listOf(
            Triple(box.left + arm, box.top, 1 shl 11),
            Triple(box.left + arm, box.bottom - arm, 1 shl 12),
            Triple(box.left, box.top + arm, 1 shl 13),
            Triple(box.right - arm, box.top + arm, 1 shl 14),
        )
        val rect = RectF()
        for ((x, y, bit) in arms) {
            val on = held and bit != 0
            if (!accented) {
                fill.color = Color.argb(if (on) 128 else 36, 255, 255, 255)
                line.color = Color.argb(if (on) 217 else 102, 255, 255, 255)
            }
            rect.set(x + inset, y + inset, x + arm - inset, y + arm - inset)
            canvas.drawRoundRect(rect, radius, radius, fill)
            canvas.drawRoundRect(rect, radius, radius, line)
        }
    }
}
