package com.paceremote.app.session

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import androidx.core.content.res.ResourcesCompat
import com.paceremote.app.Kit
import com.paceremote.app.R
import uniffi.pace_client.GestureSettings
import uniffi.pace_client.RawTouch
import uniffi.pace_client.TouchAction
import uniffi.pace_client.TouchGestures
import uniffi.pace_client.TouchOutput
import uniffi.pace_client.TouchPhase

/**
 * One surface's touches, through the recognizer every device shares
 * (`pace-client`'s `touch.rs`), and what it says to do. `host` is the view
 * whose message queue wakes it.
 */
class TouchFeed(settings: GestureSettings, private val host: View, private val perform: (TouchAction) -> Unit) {
    val gestures = TouchGestures(settings)
    private val wake = Runnable { apply(gestures.tick(SystemClock.uptimeMillis().toDouble())) }

    fun feed(event: MotionEvent) {
        val action = event.actionMasked
        // Each touch as it comes, not gathered up for the next frame: what
        // it does reaches the computer up to a frame sooner.
        if (action == MotionEvent.ACTION_DOWN) host.requestUnbufferedDispatch(event)
        // Samples the system gathered into this move, in turn, each at the
        // time it was sensed: the pointer's speed, and the path it is drawn
        // along, are read from all of them.
        if (action == MotionEvent.ACTION_MOVE) {
            for (h in 0 until event.historySize) {
                val past = ArrayList<RawTouch>(event.pointerCount)
                for (i in 0 until event.pointerCount) {
                    past += RawTouch(
                        event.getPointerId(i).toULong(),
                        event.getHistoricalX(i, h).toDouble(),
                        event.getHistoricalY(i, h).toDouble(),
                        TouchPhase.MOVED,
                    )
                }
                apply(gestures.touches(past, event.getHistoricalEventTime(h).toDouble()))
            }
        }
        val index = event.actionIndex
        val touches = ArrayList<RawTouch>(event.pointerCount)
        for (i in 0 until event.pointerCount) {
            val phase = when {
                action == MotionEvent.ACTION_CANCEL -> TouchPhase.CANCELED
                i == index && (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN) -> TouchPhase.DOWN
                i == index && (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP) -> TouchPhase.UP
                else -> TouchPhase.MOVED
            }
            touches += RawTouch(event.getPointerId(i).toULong(), event.getX(i).toDouble(), event.getY(i).toDouble(), phase)
        }
        // An event's time is on the clock `uptimeMillis` reads.
        apply(gestures.touches(touches, event.eventTime.toDouble()))
    }

    fun apply(output: TouchOutput) {
        for (action in output.actions) perform(action)
        host.removeCallbacks(wake)
        output.wakeAfterMs?.let { host.postDelayed(wake, it.toLong()) }
    }

    fun releaseAll() = apply(gestures.releaseAll())

    fun stop() {
        host.removeCallbacks(wake)
    }
}

/**
 * What the gestures draw over the picture: the ring that fills before a
 * held right click, a brief mark where a click landed, and the Dragging
 * chip while drag lock holds the button. Touches pass through it.
 */
class TouchMarksView(context: Context) : View(context) {
    private val density = resources.displayMetrics.density

    private class Dot(val x: Float, val y: Float, val at: Long)

    private val dots = ArrayList<Dot>()
    private var ringX = 0f
    private var ringY = 0f
    private var ringProgress = -1f
    private var chip = false

    /** Where the chip's top may start: below the system's bars. */
    var chipTop = 0f

    private val ringPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 3 * density
        strokeCap = Paint.Cap.ROUND
        color = Color.WHITE
        setShadowLayer(2 * density, 0f, 0f, Color.argb(160, 0, 0, 0))
    }
    private val dotFill = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val dotEdge = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.5f * density
    }
    private val chipFill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.rgb(0x1F, 0x1F, 0x1D) }
    private val chipText = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(0xF4, 0xF3, 0xF0)
        textSize = 13 * density
        textAlign = Paint.Align.CENTER
        typeface = ResourcesCompat.getFont(context, R.font.host_grotesk_medium) ?: Typeface.DEFAULT
    }
    private val arc = RectF()
    private val pill = RectF()

    init {
        isClickable = false
        isFocusable = false
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    fun mark(x: Float, y: Float) {
        dots += Dot(x, y, SystemClock.uptimeMillis())
        postInvalidateOnAnimation()
    }

    fun ring(x: Float, y: Float, progress: Float) {
        ringX = x
        ringY = y
        ringProgress = progress.coerceIn(0f, 1f)
        postInvalidateOnAnimation()
    }

    fun hideRing() {
        ringProgress = -1f
        postInvalidateOnAnimation()
    }

    fun chip(shown: Boolean) {
        chip = shown
        contentDescription = if (shown) "Dragging" else null
        postInvalidateOnAnimation()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val now = SystemClock.uptimeMillis()
        // A click's mark is there at once and fades on the kit's curve
        // (brand/README.md, "Motion": nothing grows).
        val markMs = Kit.motionEnter
        dots.removeAll { now - it.at >= markMs }
        for (dot in dots) {
            val t = (now - dot.at).toFloat() / markMs
            val fade = 1 - Kit.easing.transform(t.coerceIn(0f, 1f))
            val radius = MARK_RADIUS * density
            dotFill.color = Color.argb((90 * fade).toInt(), 255, 255, 255)
            dotEdge.color = Color.argb((205 * fade).toInt(), 255, 255, 255)
            canvas.drawCircle(dot.x, dot.y, radius, dotFill)
            canvas.drawCircle(dot.x, dot.y, radius, dotEdge)
        }
        if (ringProgress >= 0) {
            val r = RING_RADIUS * density
            arc.set(ringX - r, ringY - r, ringX + r, ringY + r)
            canvas.drawArc(arc, -90f, 360 * ringProgress, false, ringPaint)
        }
        if (chip) {
            val w = chipText.measureText("Dragging") + 28 * density
            val h = 28 * density
            val top = chipTop + 8 * density
            pill.set(width / 2 - w / 2, top, width / 2 + w / 2, top + h)
            canvas.drawRoundRect(pill, h / 2, h / 2, chipFill)
            val baseline = pill.centerY() - (chipText.ascent() + chipText.descent()) / 2
            canvas.drawText("Dragging", pill.centerX(), baseline, chipText)
        }
        if (dots.isNotEmpty()) postInvalidateOnAnimation()
    }

    private companion object {
        const val MARK_RADIUS = 20f
        const val RING_RADIUS = 34f
    }
}
