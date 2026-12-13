package com.homecommand.app

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.os.Handler
import android.os.Looper
import android.util.Log

/**
 * Calls [onChange] on the main thread when the phone's default network
 * changes: Wi-Fi to mobile data and back, or a VPN (PIA) going on or off.
 * The way to the hub may have changed with it: home may now answer, or no
 * longer, and the relay's connection went out the old way.
 */
class NetworkWatch(context: Context, private val onChange: () -> Unit) {
    private val connectivity = context.getSystemService(ConnectivityManager::class.java)
    private val main = Handler(Looper.getMainLooper())

    /** The default network last seen, from [start] on. */
    private var current: Network? = null

    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            main.post {
                if (network == current) return@post
                current = network
                changed("now $network")
            }
        }

        override fun onLost(network: Network) {
            main.post {
                if (network != current) return@post
                current = null
                changed("lost $network")
            }
        }
    }

    private fun changed(what: String) {
        Log.i(RelayMqtt.TAG, "network changed: $what")
        onChange()
    }

    /** Registering reports the network already in use; that's no change. */
    fun start() {
        current = connectivity.activeNetwork
        connectivity.registerDefaultNetworkCallback(callback)
    }

    fun stop() = connectivity.unregisterNetworkCallback(callback)
}
