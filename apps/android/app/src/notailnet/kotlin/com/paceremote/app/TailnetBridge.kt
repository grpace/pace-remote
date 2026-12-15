package com.paceremote.app

/**
 * Stands in for the Go node when scripts/build-android.sh could not build
 * it (no Go or gomobile on the machine): the app is whole without it, and
 * says so where its person would sign in.
 */
object TailnetBridge {
    const val PRESENT = false

    fun start(dir: String) {
        throw IllegalStateException("This copy of Pace Remote was built without the built-in Tailscale.")
    }
}
