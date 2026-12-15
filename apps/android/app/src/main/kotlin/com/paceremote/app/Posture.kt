package com.paceremote.app

import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.Build
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.composed
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.unit.dp
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import androidx.window.layout.FoldingFeature
import androidx.window.layout.WindowInfoTracker
import kotlinx.coroutines.launch
import uniffi.pace_client.Fold

/**
 * How the device is held, for the layouts that follow it: where a fold
 * crosses the window, and whether the device is half open.
 *
 * A foldable reports its hinge through Jetpack WindowManager
 * (`FoldingFeature`): its bounds in the window and whether it is flat or
 * half opened. Anywhere else there is no fold, and every layout is the
 * flat one. `pace_client::laptop_split` decides what a fold means for a
 * session.
 */
object Posture {
    /** The fold across the window, in density-independent pixels; null on a device without one. */
    var fold by mutableStateOf<Fold?>(null)
        private set

    /** The fold as WindowManager last gave it, and the hinge's angle as its sensor last read it. */
    private var feature: FoldingFeature? = null
    private var angle: Float? = null
    private var density = 1f

    /** The fold as each of the app's windows sees it: it crosses each differently, or not at all. */
    private val features = java.util.WeakHashMap<ComponentActivity, FoldingFeature?>()
    private var inFront: java.lang.ref.WeakReference<ComponentActivity>? = null

    /** This window has the focus: the layouts follow the fold across it. */
    fun front(activity: ComponentActivity) {
        inFront = java.lang.ref.WeakReference(activity)
        density = activity.resources.displayMetrics.density
        feature = features[activity]
        update()
    }

    /** Follows `activity`'s window from now on. */
    fun attach(activity: ComponentActivity) {
        density = activity.resources.displayMetrics.density
        if (inFront?.get() == null) inFront = java.lang.ref.WeakReference(activity)
        activity.lifecycleScope.launch {
            activity.repeatOnLifecycle(Lifecycle.State.STARTED) {
                WindowInfoTracker.getOrCreate(activity).windowLayoutInfo(activity).collect { info ->
                    val found = info.displayFeatures.filterIsInstance<FoldingFeature>().firstOrNull()
                    features[activity] = found
                    if (inFront?.get() === activity) {
                        feature = found
                        update()
                    }
                }
            }
        }
        // The hinge's own angle, where the device has the sensor: a
        // second word on whether it is half open (below).
        val sensors = activity.getSystemService(Context.SENSOR_SERVICE) as SensorManager
        val hinge = if (Build.VERSION.SDK_INT >= 30) sensors.getDefaultSensor(Sensor.TYPE_HINGE_ANGLE) else null
        if (hinge != null) {
            val listener = object : SensorEventListener {
                override fun onSensorChanged(event: SensorEvent) {
                    angle = event.values.firstOrNull()
                    update()
                }

                override fun onAccuracyChanged(sensor: Sensor, accuracy: Int) {}
            }
            activity.lifecycle.addObserver(object : DefaultLifecycleObserver {
                override fun onStart(owner: LifecycleOwner) {
                    sensors.registerListener(listener, hinge, SensorManager.SENSOR_DELAY_NORMAL)
                }

                override fun onStop(owner: LifecycleOwner) {
                    sensors.unregisterListener(listener)
                }
            })
        }
    }

    /**
     * Half open when the hinge's own sensor reads an angle a laptop is
     * used at, or, on a device without that sensor, when WindowManager
     * says so. The sensor comes first because some systems' table of
     * postures does not match their device states (the Android 15
     * emulator's foldables report a half-open device as flat, and one
     * folded nearly shut as half open): where there is a fold at all, the
     * angle is the fact.
     */
    private fun update() {
        if (standIn != null) return
        val now = feature?.let {
            val bent = angle?.let { a -> a in HALF_OPEN_FROM..HALF_OPEN_TO }
            Fold(
                halfOpen = bent ?: (it.state == FoldingFeature.State.HALF_OPENED),
                x = it.bounds.left / density.toDouble(), y = it.bounds.top / density.toDouble(),
                width = it.bounds.width() / density.toDouble(), height = it.bounds.height() / density.toDouble(),
            )
        }
        if (now != fold) {
            fold = now
            now?.let {
                Log.i(
                    "pace",
                    "posture: ${if (it.halfOpen) "half open" else "flat"}, crease at y ${it.y}, ${it.height} tall, " +
                        "${it.width} wide, hinge ${angle ?: "unread"}",
                )
            }
        }
    }

    /** The hinge angles, in degrees, a device stood up like a laptop is at. */
    private const val HALF_OPEN_FROM = 30f
    private const val HALF_OPEN_TO = 150f

    private var standIn: Fold? = null

    /**
     * `--ez PaceFoldPose true` stands in for a device stood up like a
     * laptop, on an emulator or a device with no hinge: half open, its
     * crease across the middle of the window, `--ei PaceFoldCrease` tall.
     * A debug build's testing aid.
     */
    fun standIn(widthDp: Double, heightDp: Double, crease: Double) {
        val fold = Fold(true, 0.0, heightDp / 2 - crease / 2, widthDp, crease)
        standIn = fold
        this.fold = fold
    }
}

/**
 * Keeps a floating control (the page dock) wholly on one side of a
 * half-open crease (`clear_of_crease`), by moving it, and narrowing it to
 * that side when it is wider; it stays where it was laid out on a device
 * that is flat or has no fold.
 */
fun androidx.compose.ui.Modifier.keptOffCrease(
    /** How far it keeps from the window's sides, as the page's own margin does. */
    margin: androidx.compose.ui.unit.Dp = 0.dp,
): androidx.compose.ui.Modifier = composed {
    val fold = Posture.fold
    val density = androidx.compose.ui.platform.LocalDensity.current.density
    val root = androidx.compose.ui.platform.LocalView.current.rootView
    var bounds by remember { mutableStateOf<androidx.compose.ui.geometry.Rect?>(null) }
    val clear = bounds?.takeIf { fold?.halfOpen == true && root.width > 0 }?.let { b ->
        val d = density.toDouble()
        val c = uniffi.pace_client.clearOfCrease(
            fold,
            uniffi.pace_client.PlaceRect(b.left / d, b.top / d, b.width / d, b.height / d),
            uniffi.pace_client.PlaceRect(
                margin.value.toDouble(), 0.0, root.width / d - 2 * margin.value, root.height / d,
            ),
        )
        Triple(Math.round(c.x * d - b.left).toInt(), Math.round(c.y * d - b.top).toInt(), Math.round(c.width * d).toInt())
    }
    // Measured where it was laid out, before the move, which happens in
    // placing: the move never feeds back into it.
    this
        .onGloballyPositioned { bounds = it.boundsInWindow() }
        .layout { measurable, constraints ->
            val narrow = clear?.third?.coerceIn(constraints.minWidth, constraints.maxWidth)
            val placeable = measurable.measure(if (narrow != null) constraints.copy(maxWidth = narrow) else constraints)
            layout(placeable.width, placeable.height) {
                placeable.place(clear?.first ?: 0, clear?.second ?: 0)
            }
        }
}

/**
 * Padding that lays a dialog or sheet out on one side of a half-open
 * crease (`dialog_room`): in the laptop pose above it when it takes
 * typing (the keyboard comes up below) and below it otherwise, as iOS
 * places its own; right of it held as a book. None on a flat device.
 */
@androidx.compose.runtime.Composable
fun dialogRoomPadding(typing: Boolean): androidx.compose.foundation.layout.PaddingValues {
    val fold = Posture.fold
    val density = androidx.compose.ui.platform.LocalDensity.current
    // The app's window, which the fold is given in: a dialog's own window
    // has no size yet when it is first laid out.
    var context = androidx.compose.ui.platform.LocalContext.current
    while (context !is android.app.Activity && context is android.content.ContextWrapper) context = context.baseContext
    val activity = context as? android.app.Activity
    if (fold?.halfOpen != true || activity == null) return androidx.compose.foundation.layout.PaddingValues()
    val window = androidx.window.layout.WindowMetricsCalculator.getOrCreate().computeCurrentWindowMetrics(activity).bounds
    val w = window.width() / density.density.toDouble()
    val h = window.height() / density.density.toDouble()
    val room = uniffi.pace_client.dialogRoom(fold, uniffi.pace_client.PlaceRect(0.0, 0.0, w, h), typing)
    return androidx.compose.foundation.layout.PaddingValues(
        start = room.x.toFloat().dp,
        top = room.y.toFloat().dp,
        end = (w - room.x - room.width).toFloat().coerceAtLeast(0f).dp,
        bottom = (h - room.y - room.height).toFloat().coerceAtLeast(0f).dp,
    )
}
