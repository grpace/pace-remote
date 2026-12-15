package com.paceremote.app

import com.paceremote.tailnet.Interfaces
import com.paceremote.tailnet.Tailnet
import java.net.NetworkInterface

/**
 * The Go node the app carries (`go/tailnet/mobile`, through gomobile):
 * this file is built in only when scripts/build-android.sh built the
 * node's library.
 */
object TailnetBridge {
    const val PRESENT = true
    private var told = false

    @Synchronized
    fun start(dir: String) {
        if (!told) {
            // Android does not let an app read its network interfaces
            // the way Go does, and the node cannot start without them.
            Tailnet.useInterfaces(DeviceInterfaces)
            told = true
        }
        Tailnet.start(dir)
    }
}

/**
 * The device's network interfaces, one a line, as `go/tailnet/mobile`
 * reads them: name index mtu up broadcast loopback pointToPoint multicast
 * | addr/prefix …
 */
private object DeviceInterfaces : Interfaces {
    override fun list(): String = buildString {
        val all = runCatching { NetworkInterface.getNetworkInterfaces()?.toList() }.getOrNull().orEmpty()
        for (nic in all) {
            runCatching {
                append(nic.name).append(' ').append(nic.index).append(' ').append(nic.mtu).append(' ')
                append(nic.isUp).append(' ').append(!nic.isLoopback && !nic.isPointToPoint).append(' ')
                append(nic.isLoopback).append(' ').append(nic.isPointToPoint).append(' ')
                append(nic.supportsMulticast()).append(" |")
                for (address in nic.interfaceAddresses) {
                    val host = address.address?.hostAddress ?: continue
                    append(' ').append(host.substringBefore('%')).append('/').append(address.networkPrefixLength)
                }
                append('\n')
            }
        }
    }
}
