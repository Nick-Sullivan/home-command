package com.homecommand.app

import android.app.Activity
import android.content.Intent
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/**
 * Opens the Roborock app for lib/vacuum/roborock_app.dart. Android hides
 * every app that isn't in the manifest's <queries>, so without its entry
 * there it looks as if it isn't installed.
 */
class AppChannel(messenger: BinaryMessenger, private val activity: Activity) :
    MethodChannel.MethodCallHandler {
    init {
        MethodChannel(messenger, CHANNEL).setMethodCallHandler(this)
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        if (call.method != "openRoborock") return result.notImplemented()
        val launch = activity.packageManager.getLaunchIntentForPackage(ROBOROCK)
            ?: return result.success(false)
        (call.arguments as String?)?.let { duid ->
            // What its own home-screen widget sends (4.78.12). Undocumented:
            // if an update drops it, the app just opens.
            launch.putExtra("goto_device", duid)
                .putExtra("goto_device_type", "appwidget")
                .putExtra("goto_device_by_appwidget", true)
                // Already running, it would only come to the front as it was.
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TASK)
        }
        activity.startActivity(launch)
        result.success(true)
    }

    companion object {
        const val CHANNEL = "homecommand/apps"
        const val ROBOROCK = "com.roborock.smart"
    }
}
