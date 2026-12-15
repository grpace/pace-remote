package com.paceremote.app

import android.os.Build
import android.view.HapticFeedbackConstants
import android.view.View

/**
 * The kit's one haptic vocabulary (brand/README.md, "Haptics"): four words,
 * each meaning one thing. Nothing buzzes for a plain button that already
 * shows its press, or for a keystroke.
 */
object Haptics {
    /** A choice moved: a tab, a Select, a Switch, a latched key, a gesture's tick. */
    fun selection(view: View) {
        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
    }

    /** Something waited on arrived: a device joined, a computer woke. */
    fun success(view: View) {
        view.performHapticFeedback(if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.VIRTUAL_KEY)
    }

    /** It needs attention but goes on: a session reconnecting. */
    fun warning(view: View) {
        view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
    }

    /** It failed or was refused. */
    fun error(view: View) {
        view.performHapticFeedback(if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.REJECT else HapticFeedbackConstants.LONG_PRESS)
    }
}
