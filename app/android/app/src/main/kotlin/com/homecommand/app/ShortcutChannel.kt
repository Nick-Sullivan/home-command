package com.homecommand.app

import android.content.Intent
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/**
 * The screen a launcher shortcut (res/xml/shortcuts.xml) asked for, passed
 * to lib/home/launch_shortcuts.dart. The one the app started with waits
 * until Dart takes it; later ones are sent as they come.
 */
class ShortcutChannel(messenger: BinaryMessenger, started: Intent?) :
    MethodChannel.MethodCallHandler {
    private val channel = MethodChannel(messenger, CHANNEL)
    private var pending: String? = screenOf(started)

    init {
        channel.setMethodCallHandler(this)
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        if (call.method == "take") {
            result.success(pending)
            pending = null
        } else {
            result.notImplemented()
        }
    }

    fun opened(intent: Intent) {
        screenOf(intent)?.let { channel.invokeMethod("open", it) }
    }

    private fun screenOf(intent: Intent?): String? = intent?.getStringExtra(EXTRA)

    companion object {
        const val CHANNEL = "homecommand/shortcuts"
        const val EXTRA = "screen"
    }
}
