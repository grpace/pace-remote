package com.paceremote.app

import android.graphics.Canvas
import android.graphics.ColorFilter
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.drawable.Drawable
import android.os.Build
import android.view.RoundedCorner
import android.view.View
import android.view.WindowInsets
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Outline
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import kotlin.math.PI
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.ln
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.sin
import kotlin.math.sqrt

// The kit's corners (brand/README.md, "Concentric Corners" and "Continuous
// Corners"): one curve, the same numbers as `pace_brand::corner`.

internal object Curve {
    /** The smallest radius that is continuous; under it, a circle. */
    const val FROM = Tokens.Radius.Continuous.from

    /** The curve's box, as a share of the radius. */
    private const val EXTENT = Tokens.Radius.Continuous.extent

    /** Where a circle crosses its corner's diagonal, as a share of the radius: 1 - 1/sqrt(2). */
    private const val DIAGONAL = 0.29289323f

    /**
     * The box and exponent of a corner of `radius` on a shape whose shorter
     * side is `short`, both in points. A fully round end, and a corner
     * under [FROM], is a circle.
     */
    fun box(radius: Float, short: Float): Pair<Float, Float> {
        val half = (short / 2f).coerceAtLeast(0f)
        val r = radius.coerceIn(0f, half)
        if (r < FROM || r >= half) return r to 2f
        val e = min(EXTENT * r, half)
        return e to (ln(2f) / -ln(1f - DIAGONAL * r / e))
    }

    /**
     * Walks a rectangle's outline clockwise from its top left corner, with
     * `radii` in points for the top left, top right, bottom right and
     * bottom left. `density` is pixels to a point.
     */
    inline fun outline(width: Float, height: Float, radii: FloatArray, density: Float, point: (Float, Float) -> Unit) {
        val short = min(width, height) / density
        for (i in 0 until 4) {
            val atX = if (i == 1 || i == 2) width else 0f
            val atY = if (i >= 2) height else 0f
            val sx = if (i == 1 || i == 2) -1f else 1f
            val sy = if (i >= 2) -1f else 1f
            val (boxPoints, n) = box(radii[i], short)
            val e = boxPoints * density
            if (e <= 0f) {
                point(atX, atY)
                continue
            }
            val cx = atX + sx * e
            val cy = atY + sy * e
            val steps = ceil(sqrt(e) * 2.5f).toInt().coerceIn(3, 24)
            for (s in 0..steps) {
                val t = s.toFloat() / steps * (PI.toFloat() / 2f)
                val c = cos(t).coerceAtLeast(0f).pow(2f / n)
                val d = sin(t).coerceAtLeast(0f).pow(2f / n)
                val a = if (i % 2 == 0) c else d
                val b = if (i % 2 == 0) d else c
                point(cx - sx * e * a, cy - sy * e * b)
            }
        }
    }
}

/** A rectangle with the kit's continuous corners, each its own, by where it is on the screen. */
@Immutable
class ContinuousShape(
    private val topLeft: Dp,
    private val topRight: Dp,
    private val bottomRight: Dp,
    private val bottomLeft: Dp,
) : Shape {
    override fun createOutline(size: Size, layoutDirection: LayoutDirection, density: Density): Outline {
        val radii = floatArrayOf(topLeft.value, topRight.value, bottomRight.value, bottomLeft.value)
        val path = Path()
        var first = true
        Curve.outline(size.width, size.height, radii, density.density) { x, y ->
            if (first) path.moveTo(x, y) else path.lineTo(x, y)
            first = false
        }
        path.close()
        return Outline.Generic(path)
    }

    override fun equals(other: Any?) = other is ContinuousShape && other.topLeft == topLeft &&
        other.topRight == topRight && other.bottomRight == bottomRight && other.bottomLeft == bottomLeft

    override fun hashCode() = 31 * (31 * (31 * topLeft.hashCode() + topRight.hashCode()) + bottomRight.hashCode()) + bottomLeft.hashCode()
}

/** The same curve for a surface drawn by a view rather than by Compose (the laptop deck's trackpad). */
class ContinuousDrawable(
    private val fill: Int,
    private val line: Int,
    private val radius: Dp,
    private val density: Float,
) : Drawable() {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val path = android.graphics.Path()

    override fun onBoundsChange(bounds: android.graphics.Rect) {
        path.reset()
        val inset = density / 2f
        val r = radius.value
        var first = true
        Curve.outline(bounds.width() - 2 * inset, bounds.height() - 2 * inset, floatArrayOf(r, r, r, r), density) { x, y ->
            if (first) path.moveTo(x + inset, y + inset) else path.lineTo(x + inset, y + inset)
            first = false
        }
        path.close()
    }

    override fun draw(canvas: Canvas) {
        paint.style = Paint.Style.FILL
        paint.color = fill
        canvas.drawPath(path, paint)
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = density
        paint.color = line
        canvas.drawPath(path, paint)
    }

    override fun setAlpha(alpha: Int) {
        paint.alpha = alpha
    }

    override fun setColorFilter(colorFilter: ColorFilter?) {
        paint.colorFilter = colorFilter
    }

    @Deprecated("Deprecated in Java")
    override fun getOpacity() = PixelFormat.TRANSLUCENT
}

/** The display's corners where this window reaches them; 0 where it has none, or the system does not say. */
@Immutable
data class ScreenCorners(
    val topLeft: Dp = 0.dp,
    val topRight: Dp = 0.dp,
    val bottomRight: Dp = 0.dp,
    val bottomLeft: Dp = 0.dp,
) {
    /**
     * The shape of something `left`, `top`, `right` and `bottom` from the
     * window's edges: a corner that lies inside the screen's curve turns
     * about the same center, and any other keeps `own`.
     */
    fun shape(own: Dp, left: Dp, top: Dp, right: Dp, bottom: Dp): Shape {
        fun at(screen: Dp, a: Dp, b: Dp): Dp {
            val inset = maxOf(a, b)
            return if (inset < screen) Kit.concentric(screen, inset) else own
        }
        return Kit.continuous(
            at(topLeft, left, top), at(topRight, right, top), at(bottomRight, right, bottom), at(bottomLeft, left, bottom),
        )
    }
}

/** The screen's corners for this window, following a rotation or a resize. */
@Composable
fun rememberScreenCorners(): ScreenCorners {
    val view = LocalView.current
    val density = LocalDensity.current.density
    var corners by remember(view, density) { mutableStateOf(Kit.screenCorner(view.rootWindowInsets, density)) }
    DisposableEffect(view, density) {
        val read = View.OnLayoutChangeListener { changed, _, _, _, _, _, _, _, _ ->
            val now = Kit.screenCorner(changed.rootWindowInsets, density)
            if (now != corners) corners = now
        }
        view.addOnLayoutChangeListener(read)
        onDispose { view.removeOnLayoutChangeListener(read) }
    }
    return corners
}

/** Android 12 and up: the display's `RoundedCorner` at each corner. Before it, none. */
internal fun readScreenCorners(insets: WindowInsets?, density: Float): ScreenCorners {
    if (BuildConfig.DEBUG && Launch.screenCorner > 0) {
        // `--ei PaceScreenCorner 44`: an emulator's display has no corners to read.
        val r = Launch.screenCorner.dp
        return ScreenCorners(r, r, r, r)
    }
    if (Build.VERSION.SDK_INT < 31 || insets == null) return ScreenCorners()
    fun at(position: Int) = ((insets.getRoundedCorner(position)?.radius ?: 0) / density).dp
    return ScreenCorners(
        at(RoundedCorner.POSITION_TOP_LEFT), at(RoundedCorner.POSITION_TOP_RIGHT),
        at(RoundedCorner.POSITION_BOTTOM_RIGHT), at(RoundedCorner.POSITION_BOTTOM_LEFT),
    )
}
