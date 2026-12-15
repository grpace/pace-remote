package com.paceremote.app

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.provider.Settings.Global
import uniffi.pace_client.ClientException
import uniffi.pace_client.TailnetNode
import uniffi.pace_client.lanFound
import uniffi.pace_client.lanLost
import uniffi.pace_client.lanServiceType
import uniffi.pace_client.setTailnetNode

// The two ways this app reaches a computer beside the Tailscale app
// (`pace_network::reach`): the Tailscale built into Pace Remote, and the
// local network. Both are the Rust core's to use; the app only starts the
// first and looks for computers on the second, with what Android gives
// for each.

/**
 * The Tailscale built into the app: Go code it carries (`go/tailnet`,
 * through gomobile; `TailnetBridge`), started here and used by the Rust
 * core from then on. Nothing reaches a network until its person signs it
 * in (Settings, Tailscale).
 */
object BuiltInTailnet : TailnetNode {
    override fun start(dir: String) {
        try {
            TailnetBridge.start(dir)
        } catch (e: Exception) {
            throw ClientException.Failed(e.message ?: e.toString())
        }
    }

    /**
     * Gives the core this app's node, and this device's own name for it
     * on the tailnet. Before the device is opened.
     */
    fun install(context: Context) {
        val name = Global.getString(context.contentResolver, Global.DEVICE_NAME)
            ?.takeIf { it.isNotBlank() } ?: Build.MODEL ?: "android"
        setTailnetNode(this, name)
    }
}

/**
 * Looks for the fleet's computers on the local network with the system's
 * own service discovery. What it finds is only where to try: the computer
 * there must still prove the key the fleet lists (`pace_network::lan`).
 */
object LanBrowser {
    private var started = false

    /** Services found and not yet resolved; the system resolves one at a time. */
    private val waiting = ArrayDeque<NsdServiceInfo>()
    private var resolving = false

    fun start(context: Context) {
        if (started) return
        started = true
        val nsd = context.applicationContext.getSystemService(Context.NSD_SERVICE) as? NsdManager ?: return
        val listener = object : NsdManager.DiscoveryListener {
            override fun onServiceFound(info: NsdServiceInfo) = found(nsd, info)
            override fun onServiceLost(info: NsdServiceInfo) {
                info.serviceName?.let { lanLost(it) }
            }
            override fun onDiscoveryStarted(type: String) {}
            override fun onDiscoveryStopped(type: String) {}
            override fun onStartDiscoveryFailed(type: String, error: Int) {
                started = false
            }
            override fun onStopDiscoveryFailed(type: String, error: Int) {}
        }
        runCatching { nsd.discoverServices(lanServiceType(), NsdManager.PROTOCOL_DNS_SD, listener) }
            .onFailure { started = false }
    }

    @Synchronized
    private fun found(nsd: NsdManager, info: NsdServiceInfo) {
        // Held to a few dozen: anyone on the network can announce.
        if (waiting.size >= 64) return
        waiting.addLast(info)
        next(nsd)
    }

    @Synchronized
    private fun next(nsd: NsdManager) {
        if (resolving) return
        val info = waiting.removeFirstOrNull() ?: return
        resolving = true
        val done = {
            synchronized(this) { resolving = false }
            next(nsd)
        }
        @Suppress("DEPRECATION")
        runCatching {
            nsd.resolveService(info, object : NsdManager.ResolveListener {
                override fun onServiceResolved(resolved: NsdServiceInfo) {
                    val host = resolved.host?.hostAddress
                    val port = resolved.port
                    if (host != null && port in 1..65535) {
                        lanFound(resolved.serviceName, host, port.toUShort())
                    }
                    done()
                }
                override fun onResolveFailed(info: NsdServiceInfo, error: Int) = done()
            })
        }.onFailure { done() }
    }
}
