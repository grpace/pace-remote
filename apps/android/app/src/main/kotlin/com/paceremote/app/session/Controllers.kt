package com.paceremote.app.session

import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.hardware.input.InputManager
import android.hardware.lights.Light
import android.hardware.lights.LightState
import android.hardware.lights.LightsManager
import android.hardware.lights.LightsRequest
import android.os.Build
import android.os.CombinedVibration
import android.os.Handler
import android.os.HandlerThread
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.util.Log
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import androidx.annotation.RequiresApi
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.paceremote.app.mainHandler
import uniffi.pace_client.ControllerCaps
import uniffi.pace_client.ControllerFinger
import uniffi.pace_client.ControllerKind
import uniffi.pace_client.ControllerListener
import uniffi.pace_client.ControllerMotion
import uniffi.pace_client.ControllerState
import uniffi.pace_client.Session
import java.util.concurrent.ConcurrentHashMap
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * What a controller asks of the app rather than of the game: the Session
 * Bar, opened by Back and Start held together for a second, and keys for
 * it while it is open.
 */
sealed class PadAsk {
    /** Open the Session Bar, or fold it if it is open. */
    object Bar : PadAsk()

    /** The D-pad moved along the open bar (-1 left, 1 right). */
    data class Move(val by: Int) : PadAsk()

    /** A chose what has the focus. */
    object Choose : PadAsk()

    /** B folded the bar. */
    object Close : PadAsk()
}

/**
 * Game controllers connected to this device, passed to the host for the
 * session: each one in a slot (the lowest free, 0 to 3; the core sends no
 * more than the host takes), its whole state on every change in the
 * standard layout, and rumble back through its motors. When the host
 * presents a controller's motion or touchpad it asks for them, and only
 * then are its sensors read; a color a game sets is shown on its light.
 *
 * Every button Android hands the app reaches the game. The Session Bar
 * opens from a controller when Back and Start are held together for a
 * second (the game sees them pressed until then); while it is open the
 * D-pad moves along it, A chooses, B folds it, and the game sees every
 * controller at rest.
 *
 * Android delivers a controller's events to the window with the focus, on
 * the main thread (`PaceWindow` hands them here). A window that loses the
 * focus or leaves the screen puts every controller at rest on the host and
 * keeps it plugged in: a glance at the notifications does not unplug
 * player one. The controllers leave with the session.
 */
class Controllers(context: Context) {
    private val input = context.getSystemService(Context.INPUT_SERVICE) as InputManager

    /** The controllers in use, by slot, with their names. */
    var names by mutableStateOf<Map<Int, String>>(emptyMap())
        private set

    val count: Int get() = names.size

    /** Told what a controller asks of the app, on the main thread. */
    var onAsk: ((PadAsk) -> Unit)? = null

    /** A real controller arrived: the one drawn on the screen makes way. */
    var onArrived: (() -> Unit)? = null

    /**
     * A real controller arrived that does not reach the computer, with why
     * in words. Said once for each reason while the session lasts.
     */
    var onRefused: ((String) -> Unit)? = null
    private val refusalsSaid = mutableSetOf<String>()

    private var session: Session? = null

    /** The controllers in use, by input device. */
    private val pads = LinkedHashMap<Int, Pad>()

    /** Their motors, by slot: rumble arrives on the core's threads. */
    private val motors = ConcurrentHashMap<Int, Motors>()

    /** Their lights, by slot: colors arrive on the core's threads. */
    private val lights = ConcurrentHashMap<Int, PadLight>()
    private var listening = false

    @Volatile
    private var active = true

    /** Whether the Session Bar is open: controllers then work it, and the game sees them at rest. */
    @Volatile
    var barOpen = false
        set(value) {
            if (field == value) return
            field = value
            for (pad in pads.values) pad.changed()
        }

    private val rumble = object : ControllerListener {
        override fun rumble(slot: UByte, low: UShort, high: UShort, durationMs: UShort) {
            val motor = motors[slot.toInt()] ?: return
            rumbleHandler.post { motor.play(low.toInt(), high.toInt(), durationMs.toInt()) }
        }

        override fun features(slot: UByte, motion: Boolean, touchpad: Boolean) {
            val at = slot.toInt()
            mainHandler.post { pads.values.firstOrNull { it.slot == at }?.sense(motion, touchpad) }
        }

        override fun light(slot: UByte, red: UByte, green: UByte, blue: UByte) {
            val light = lights[slot.toInt()] ?: return
            rumbleHandler.post { light.show(red.toInt(), green.toInt(), blue.toInt()) }
        }
    }

    private val watch = object : InputManager.InputDeviceListener {
        override fun onInputDeviceAdded(id: Int) {
            InputDevice.getDevice(id)?.let { arrived(it) }
        }

        override fun onInputDeviceRemoved(id: Int) = left(id)

        override fun onInputDeviceChanged(id: Int) {
            val device = InputDevice.getDevice(id)
            when {
                device == null || !isController(device) -> left(id)
                id !in pads -> arrived(device)
            }
        }
    }

    /** Passes this device's controllers to `session`, and any that arrive while it lasts. */
    fun start(session: Session) {
        if (this.session !== session) {
            releasePads()
            this.session = session
            session.setControllerListener(rumble)
        }
        if (!listening) {
            input.registerInputDeviceListener(watch, mainHandler)
            listening = true
        }
        scan()
    }

    /** The session is over, or no longer the one in front: every controller leaves the host. */
    fun stop() {
        releasePads()
        if (listening) {
            input.unregisterInputDeviceListener(watch)
            listening = false
        }
        session?.setControllerListener(null)
        session = null
    }

    private fun releasePads() {
        for (pad in pads.values) {
            pad.sense(false, false)
            motors.remove(pad.slot)?.let { motor -> rumbleHandler.post { motor.stop() } }
            lights.remove(pad.slot)?.let { light -> rumbleHandler.post { light.close() } }
            session?.controllerLeft(pad.slot.toUByte())
        }
        pads.clear()
        names = emptyMap()
    }

    private fun scan() {
        for (id in InputDevice.getDeviceIds()) InputDevice.getDevice(id)?.let { arrived(it) }
    }

    private fun arrived(device: InputDevice) {
        val session = session ?: return
        if (device.id in pads || !isController(device)) return
        onArrived?.invoke()
        val used = pads.values.map { it.slot }.toSet()
        val slot = (0 until SLOTS).firstOrNull { it !in used } ?: return
        val motor = Motors(device)
        val pad = Pad(device, slot)
        pads[device.id] = pad
        if (motor.present) motors[slot] = motor
        val light = PadLight.of(device)
        if (light != null) lights[slot] = light
        names = names + (slot to device.name.ifEmpty { "Controller" })
        val caps = ControllerCaps(
            rumble = motor.present,
            motion = pad.hasMotion,
            touchpad = pad.hasTouchpad,
            light = light != null,
        )
        session.controllerArrived(slot.toUByte(), kind(device), caps)
        session.controllerRefused(slot.toUByte(), device.name.ifEmpty { "Controller" })
            ?.takeIf { refusalsSaid.add(it) }
            ?.let { onRefused?.invoke(it) }
        Log.i("pace", "controllers: ${device.name} in slot $slot, $caps")
    }

    private fun left(id: Int) {
        val pad = pads.remove(id) ?: return
        pad.sense(false, false)
        motors.remove(pad.slot)?.let { motor -> rumbleHandler.post { motor.stop() } }
        lights.remove(pad.slot)?.let { light -> rumbleHandler.post { light.close() } }
        names = names - pad.slot
        session?.controllerLeft(pad.slot.toUByte())
        Log.i("pace", "controllers: slot ${pad.slot} left")
    }

    /**
     * The window lost the focus or left the screen, or got it back: away,
     * every controller is at rest on the host and stays plugged in. What
     * was held meanwhile is not known, so it starts again from nothing.
     */
    fun setActive(on: Boolean) {
        if (active == on) return
        active = on
        for (pad in pads.values) pad.setActive(on)
        if (on && session != null) scan()
    }

    /** A key from a controller in use: taken for the game. */
    fun key(event: KeyEvent): Boolean {
        val pad = pads[event.deviceId] ?: return false
        if (event.action != KeyEvent.ACTION_DOWN && event.action != KeyEvent.ACTION_UP) return false
        return pad.key(event.keyCode, event.action == KeyEvent.ACTION_DOWN)
    }

    /** A stick, trigger or hat from a controller in use: taken for the game. */
    fun motion(event: MotionEvent): Boolean {
        if (event.source and InputDevice.SOURCE_JOYSTICK != InputDevice.SOURCE_JOYSTICK) return false
        if (event.actionMasked != MotionEvent.ACTION_MOVE) return false
        val pad = pads[event.deviceId] ?: return false
        pad.read(event)
        return true
    }

    /**
     * A finger on a controller's touch surface. Android gives that surface
     * to the system's pointer, and hands an app its fingers only while the
     * app holds pointer capture (Lock the Mouse), so that is when they
     * reach the game.
     */
    fun capturedTouch(event: MotionEvent): Boolean {
        if (event.source and InputDevice.SOURCE_TOUCHPAD != InputDevice.SOURCE_TOUCHPAD) return false
        val pad = pads[event.deviceId] ?: return false
        return pad.touch(event)
    }

    /**
     * One controller: its keys and axes, Back and Start held toward the
     * Session Bar, and while the bar is open, the D-pad, A and B for it
     * with the game seeing rest. Everything here runs on the main thread.
     */
    private inner class Pad(device: InputDevice, val slot: Int) {
        private val layout = Layout(device)
        private var keys = 0
        private var hat = 0
        private var leftKey = false
        private var rightKey = false
        private var leftX: Short = 0
        private var leftY: Short = 0
        private var rightX: Short = 0
        private var rightY: Short = 0
        private var leftTrigger: UShort = 0u
        private var rightTrigger: UShort = 0u

        /** Buttons down at the last change, for presses. */
        private var last = 0

        /** Buttons kept from the game until let go: those that opened or worked the bar. */
        private var heldBack = 0

        /** Counts each Back and Start hold, so a hold let go early opens nothing. */
        private var hold = 0

        private val sensors: PadSensors? = if (Build.VERSION.SDK_INT >= 31) PadSensors.of(device) else null
        private var touchOn = false

        /** Each finger's number, kept while it stays down, and the next to give. */
        private val contacts = HashMap<Int, UByte>()
        private var nextContact = 0
        private var saidFingers = false

        val hasMotion: Boolean get() = sensors != null

        /** A controller that is also a pointer: Android's way of showing it has a touch surface. */
        val hasTouchpad: Boolean = device.supportsSource(InputDevice.SOURCE_MOUSE)

        /** Reads the motion sensors and the touch surface while the host asks for them. */
        fun sense(motion: Boolean, touchpad: Boolean) {
            if (Build.VERSION.SDK_INT >= 31) {
                val session = session
                if (motion && session != null) {
                    sensors?.start { reading ->
                        if (active && !barOpen) session.controllerMotion(slot.toUByte(), reading)
                    }
                } else {
                    sensors?.stop()
                }
            }
            touchOn = touchpad && hasTouchpad
            if (!touchOn) liftFingers()
        }

        /** A touch on the controller's surface: taken for the game while the host presents it. */
        fun touch(event: MotionEvent): Boolean {
            if (!touchOn) return false
            val surface = event.device ?: return false
            val x = surface.getMotionRange(MotionEvent.AXIS_X, InputDevice.SOURCE_TOUCHPAD) ?: return false
            val y = surface.getMotionRange(MotionEvent.AXIS_Y, InputDevice.SOURCE_TOUCHPAD) ?: return false
            if (!active || barOpen) {
                liftFingers()
                return true
            }
            val lifted = when (event.actionMasked) {
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> -1
                MotionEvent.ACTION_POINTER_UP -> event.actionIndex
                else -> null
            }
            var first: ControllerFinger? = null
            var second: ControllerFinger? = null
            val seen = HashSet<Int>()
            if (lifted != -1) {
                for (i in 0 until event.pointerCount) {
                    if (i == lifted) continue
                    val pointer = event.getPointerId(i)
                    seen += pointer
                    val id = contacts.getOrPut(pointer) {
                        nextContact = (nextContact + 1) and 0x7F
                        nextContact.toUByte()
                    }
                    val finger = ControllerFinger(
                        id,
                        ((event.getX(i) - x.min) / x.range).coerceIn(0f, 1f),
                        ((event.getY(i) - y.min) / y.range).coerceIn(0f, 1f),
                    )
                    if (first == null) first = finger else if (second == null) second = finger
                }
            }
            contacts.keys.retainAll(seen)
            saidFingers = first != null
            session?.controllerTouch(slot.toUByte(), first, second)
            return true
        }

        private fun liftFingers() {
            contacts.clear()
            if (saidFingers) {
                saidFingers = false
                session?.controllerTouch(slot.toUByte(), null, null)
            }
        }

        fun key(code: Int, down: Boolean): Boolean {
            when (code) {
                // A trigger with no axis of its own is all or nothing.
                KeyEvent.KEYCODE_BUTTON_L2 -> leftKey = down
                KeyEvent.KEYCODE_BUTTON_R2 -> rightKey = down
                else -> {
                    val bit = buttonBit(code) ?: return false
                    keys = if (down) keys or (1 shl bit) else keys and (1 shl bit).inv()
                }
            }
            changed()
            return true
        }

        fun read(event: MotionEvent) {
            leftX = stick(event.getAxisValue(MotionEvent.AXIS_X))
            leftY = stick(event.getAxisValue(MotionEvent.AXIS_Y))
            rightX = stick(event.getAxisValue(layout.rightX))
            rightY = stick(event.getAxisValue(layout.rightY))
            leftTrigger = layout.left.read(event)
            rightTrigger = layout.right.read(event)
            val x = event.getAxisValue(MotionEvent.AXIS_HAT_X)
            val y = event.getAxisValue(MotionEvent.AXIS_HAT_Y)
            hat = (if (y < -0.5f) 1 shl DPAD_UP else 0) or (if (y > 0.5f) 1 shl DPAD_DOWN else 0) or
                (if (x < -0.5f) 1 shl DPAD_LEFT else 0) or (if (x > 0.5f) 1 shl DPAD_RIGHT else 0)
            changed()
        }

        fun setActive(on: Boolean) {
            keys = 0
            hat = 0
            leftKey = false
            rightKey = false
            leftX = 0
            leftY = 0
            rightX = 0
            rightY = 0
            leftTrigger = 0u
            rightTrigger = 0u
            last = 0
            heldBack = 0
            hold++
            layout.forget()
            if (!on) {
                send(REST)
                liftFingers()
            }
        }

        fun changed() {
            if (!active) return
            val physical = keys or hat
            val pressed = physical and last.inv()
            last = physical
            heldBack = heldBack and physical

            // Back and Start held together for a second open the bar.
            if (physical and COMBO == COMBO) {
                if (pressed and COMBO != 0) {
                    hold++
                    val mine = hold
                    mainHandler.postDelayed({
                        if (hold == mine && last and COMBO == COMBO) {
                            heldBack = heldBack or COMBO
                            onAsk?.invoke(PadAsk.Bar)
                        }
                    }, HOLD_MS)
                }
            } else {
                hold++
            }

            if (barOpen) {
                // Whatever works the bar stays away from the game until it
                // is let go; meanwhile the game sees the controller at rest.
                // Before the asks: B folds the bar at once, and this runs
                // again from there with the button still down.
                heldBack = heldBack or physical
                send(REST)
                liftFingers()
                if (pressed and (1 shl DPAD_LEFT) != 0) onAsk?.invoke(PadAsk.Move(-1))
                if (pressed and (1 shl DPAD_RIGHT) != 0) onAsk?.invoke(PadAsk.Move(1))
                if (pressed and (1 shl BUTTON_SOUTH) != 0) onAsk?.invoke(PadAsk.Choose)
                if (pressed and (1 shl BUTTON_EAST) != 0) onAsk?.invoke(PadAsk.Close)
                return
            }
            send(
                ControllerState(
                    buttons = (physical and heldBack.inv()).toUInt(),
                    leftX = leftX, leftY = leftY, rightX = rightX, rightY = rightY,
                    leftTrigger = if (layout.left.analog) leftTrigger else if (leftKey) UShort.MAX_VALUE else 0u,
                    rightTrigger = if (layout.right.analog) rightTrigger else if (rightKey) UShort.MAX_VALUE else 0u,
                ),
            )
        }

        private fun send(state: ControllerState) {
            session?.controllerState(slot.toUByte(), state)
        }
    }

    /** Where this controller's right stick and triggers are among Android's axes, which vary by controller. */
    private class Layout(device: InputDevice) {
        val rightX: Int
        val rightY: Int
        val left: Trigger
        val right: Trigger

        init {
            fun range(axis: Int) = device.getMotionRange(axis, InputDevice.SOURCE_JOYSTICK)
            val hasZ = range(MotionEvent.AXIS_Z) != null && range(MotionEvent.AXIS_RZ) != null
            val hasR = range(MotionEvent.AXIS_RX) != null && range(MotionEvent.AXIS_RY) != null
            var low = range(MotionEvent.AXIS_LTRIGGER)
            var high = range(MotionEvent.AXIS_RTRIGGER)
            if (low == null || high == null) {
                low = range(MotionEvent.AXIS_BRAKE)
                high = range(MotionEvent.AXIS_GAS)
            }
            var stickOnZ = hasZ
            if ((low == null || high == null) && hasZ && hasR) {
                // No axis named for the triggers, and two pairs left: Sony
                // puts the right stick on Z and RZ and the triggers on RX
                // and RY, and everyone else the other way round.
                stickOnZ = device.vendorId == VENDOR_SONY
                low = range(if (stickOnZ) MotionEvent.AXIS_RX else MotionEvent.AXIS_Z)
                high = range(if (stickOnZ) MotionEvent.AXIS_RY else MotionEvent.AXIS_RZ)
            }
            rightX = if (stickOnZ) MotionEvent.AXIS_Z else MotionEvent.AXIS_RX
            rightY = if (stickOnZ) MotionEvent.AXIS_RZ else MotionEvent.AXIS_RY
            left = Trigger(low)
            right = Trigger(high)
        }

        fun forget() {
            left.moved = false
            right.moved = false
        }
    }

    /** One analog trigger, scaled from its own range. */
    private class Trigger(private val range: InputDevice.MotionRange?) {
        val analog = range != null

        /**
         * A trigger on a centered axis rests at its minimum, but reads 0
         * until it first moves, which would be half pressed.
         */
        var moved = false

        fun read(event: MotionEvent): UShort {
            val range = range ?: return 0u
            val value = event.getAxisValue(range.axis)
            if (!moved && value == 0f) return 0u
            moved = true
            val span = range.range
            val part = if (span > 0f) (value - range.min) / span else value
            return (part.coerceIn(0f, 1f) * 65535f).roundToInt().toUShort()
        }
    }

    /**
     * A controller's motors: the heavy one and the light one where it has
     * two, one otherwise. Played on a thread of their own, so a slow call
     * into the system never holds the session's up.
     */
    private class Motors(device: InputDevice) {
        private val manager: VibratorManager? = if (Build.VERSION.SDK_INT >= 31) device.vibratorManager else null
        private val ids: IntArray = if (Build.VERSION.SDK_INT >= 31) manager?.vibratorIds ?: IntArray(0) else IntArray(0)

        @Suppress("DEPRECATION")
        private val single: Vibrator? = if (Build.VERSION.SDK_INT < 31) device.vibrator else null

        val present: Boolean get() = if (Build.VERSION.SDK_INT >= 31) ids.isNotEmpty() else single?.hasVibrator() == true

        fun play(low: Int, high: Int, ms: Int) {
            if (ms <= 0 || (low == 0 && high == 0)) {
                stop()
                return
            }
            runCatching {
                if (Build.VERSION.SDK_INT >= 31) {
                    playBoth(low, high, ms)
                } else {
                    single?.let { it.vibrate(VibrationEffect.createOneShot(ms.toLong(), amplitude(max(low, high), it))) }
                }
            }.onFailure { Log.w("pace", "rumble: ${it.message}") }
        }

        @RequiresApi(31)
        private fun playBoth(low: Int, high: Int, ms: Int) {
            val manager = manager ?: return
            if (ids.isEmpty()) return
            val all = CombinedVibration.startParallel()
            fun add(id: Int, strength: Int) {
                all.addVibrator(id, VibrationEffect.createOneShot(ms.toLong(), amplitude(strength, manager.getVibrator(id))))
            }
            if (ids.size >= 2) {
                if (low > 0) add(ids[0], low)
                if (high > 0) add(ids[1], high)
            } else {
                add(ids[0], max(low, high))
            }
            manager.vibrate(all.combine())
        }

        fun stop() {
            runCatching {
                if (Build.VERSION.SDK_INT >= 31) manager?.cancel() else single?.cancel()
            }
        }

        private fun amplitude(strength: Int, vibrator: Vibrator): Int =
            if (vibrator.hasAmplitudeControl()) (strength * 255 / 65535).coerceIn(1, 255) else VibrationEffect.DEFAULT_AMPLITUDE
    }

    /**
     * A controller's own gyroscope and accelerometer (Android 12 and later).
     * Android's axes for a controller are those the kernel's driver gives,
     * the wire's: +x right, +y up, +z toward the player.
     */
    @RequiresApi(31)
    private class PadSensors private constructor(
        private val manager: SensorManager,
        private val gyro: Sensor,
        private val accel: Sensor,
    ) : SensorEventListener {
        private var send: ((ControllerMotion) -> Unit)? = null
        private val turning = FloatArray(3)
        private val pull = FloatArray(3)

        fun start(send: (ControllerMotion) -> Unit) {
            if (this.send != null) return
            this.send = send
            manager.registerListener(this, gyro, SAMPLE_US, sensorHandler)
            manager.registerListener(this, accel, SAMPLE_US, sensorHandler)
        }

        fun stop() {
            if (send == null) return
            send = null
            manager.unregisterListener(this)
        }

        override fun onSensorChanged(event: SensorEvent) {
            val into = if (event.sensor.type == Sensor.TYPE_GYROSCOPE) turning else pull
            event.values.copyInto(into, 0, 0, 3)
            // The gyroscope leads: one reading for each of its samples.
            if (event.sensor.type != Sensor.TYPE_GYROSCOPE) return
            send?.invoke(
                ControllerMotion(turning[0], turning[1], turning[2], pull[0], pull[1], pull[2]),
            )
        }

        override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) {}

        companion object {
            /** What the wire carries at most: 125 readings a second. */
            private const val SAMPLE_US = 8000

            fun of(device: InputDevice): PadSensors? {
                val manager = device.sensorManager
                val gyro = manager.getDefaultSensor(Sensor.TYPE_GYROSCOPE) ?: return null
                val accel = manager.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) ?: return null
                return PadSensors(manager, gyro, accel)
            }
        }
    }

    /**
     * A controller's color light, held in a session of its own. Android 12
     * is the first to let an app set one: before it [of] finds none, and
     * each call below is guarded by the version too, so nothing here can
     * reach a call the system lacks.
     */
    private class PadLight @RequiresApi(31) private constructor(
        private val session: LightsManager.LightsSession,
        private val light: Light,
    ) {
        fun show(red: Int, green: Int, blue: Int) {
            if (Build.VERSION.SDK_INT < 31) return
            val color = (0xFF shl 24) or (red shl 16) or (green shl 8) or blue
            runCatching {
                session.requestLights(
                    LightsRequest.Builder()
                        .addLight(light, LightState.Builder().setColor(color).build())
                        .build(),
                )
            }.onFailure { Log.w("pace", "light: ${it.message}") }
        }

        fun close() {
            if (Build.VERSION.SDK_INT < 31) return
            runCatching { session.close() }
        }

        companion object {
            fun of(device: InputDevice): PadLight? = if (Build.VERSION.SDK_INT < 31) null else runCatching {
                val manager = device.lightsManager
                val light = manager.lights.firstOrNull { it.hasRgbControl() } ?: return null
                PadLight(manager.openSession(), light)
            }.getOrNull()
        }
    }

    private companion object {
        const val SLOTS = 4

        /** How long Back and Start are held to open the bar: the desktop viewer's second. */
        const val HOLD_MS = 1000L

        // The wire's button bits (`pace_client::ControllerState`).
        const val BUTTON_SOUTH = 0
        const val BUTTON_EAST = 1
        const val BUTTON_BACK = 4
        const val BUTTON_START = 6
        const val DPAD_UP = 11
        const val DPAD_DOWN = 12
        const val DPAD_LEFT = 13
        const val DPAD_RIGHT = 14
        const val COMBO = (1 shl BUTTON_BACK) or (1 shl BUTTON_START)

        const val VENDOR_MICROSOFT = 0x045E
        const val VENDOR_SONY = 0x054C
        const val VENDOR_NINTENDO = 0x057E

        val REST = ControllerState(0u, 0, 0, 0, 0, 0u, 0u)

        val rumbleHandler: Handler by lazy { Handler(HandlerThread("pace-rumble").apply { start() }.looper) }

        /** Where a controller's sensors are read, off the main thread. */
        val sensorHandler: Handler by lazy { Handler(HandlerThread("pace-pad-sensors").apply { start() }.looper) }

        fun buttonBit(code: Int): Int? = when (code) {
            KeyEvent.KEYCODE_BUTTON_A -> BUTTON_SOUTH
            KeyEvent.KEYCODE_BUTTON_B -> BUTTON_EAST
            KeyEvent.KEYCODE_BUTTON_X -> 2
            KeyEvent.KEYCODE_BUTTON_Y -> 3
            KeyEvent.KEYCODE_BUTTON_SELECT, KeyEvent.KEYCODE_BACK -> BUTTON_BACK
            KeyEvent.KEYCODE_BUTTON_MODE -> 5
            KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_MENU -> BUTTON_START
            KeyEvent.KEYCODE_BUTTON_THUMBL -> 7
            KeyEvent.KEYCODE_BUTTON_THUMBR -> 8
            KeyEvent.KEYCODE_BUTTON_L1 -> 9
            KeyEvent.KEYCODE_BUTTON_R1 -> 10
            KeyEvent.KEYCODE_DPAD_UP -> DPAD_UP
            KeyEvent.KEYCODE_DPAD_DOWN -> DPAD_DOWN
            KeyEvent.KEYCODE_DPAD_LEFT -> DPAD_LEFT
            KeyEvent.KEYCODE_DPAD_RIGHT -> DPAD_RIGHT
            KeyEvent.KEYCODE_MEDIA_RECORD -> 15
            else -> null
        }

        /** The wire's range: -32768 to 32767, positive right and down, with no dead zone (the game applies its own). */
        fun stick(value: Float): Short {
            val scaled = if (value < 0) value * 32768f else value * 32767f
            return scaled.roundToInt().coerceIn(-32768, 32767).toShort()
        }

        /** A real controller: it has sticks, or game buttons and no typing keys. */
        fun isController(device: InputDevice): Boolean {
            if (device.isVirtual) return false
            val sources = device.sources
            val joystick = sources and InputDevice.SOURCE_JOYSTICK == InputDevice.SOURCE_JOYSTICK
            val gamepad = sources and InputDevice.SOURCE_GAMEPAD == InputDevice.SOURCE_GAMEPAD
            if (joystick) return true
            if (!gamepad || device.keyboardType == InputDevice.KEYBOARD_TYPE_ALPHABETIC) return false
            return device.hasKeys(KeyEvent.KEYCODE_BUTTON_A).firstOrNull() == true
        }

        fun kind(device: InputDevice): ControllerKind = when (device.vendorId) {
            VENDOR_MICROSOFT -> ControllerKind.XBOX
            VENDOR_SONY -> ControllerKind.PLAY_STATION
            VENDOR_NINTENDO -> ControllerKind.NINTENDO
            else -> ControllerKind.GENERIC
        }
    }
}
