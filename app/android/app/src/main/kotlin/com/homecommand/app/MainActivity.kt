package com.homecommand.app

import android.content.Intent
import android.os.Build
import android.os.Bundle
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

class MainActivity : FlutterActivity() {
    private var network: NetworkWatch? = null
    private var shortcuts: ShortcutChannel? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // The app's first frame looks the same as Android's launch screen
        // (lib/home/loading_house.dart), so swap straight to it: by default
        // Android fades the picture out first, which shows as a blink.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            splashScreen.setOnExitAnimationListener { it.remove() }
        }
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        shortcuts = ShortcutChannel(flutterEngine.dartExecutor.binaryMessenger, intent)
        AppChannel(flutterEngine.dartExecutor.binaryMessenger, this)
        val tls = HubTls()
        tls.startLink = intent?.dataString
        val channel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, HubTls.CHANNEL)
        channel.setMethodCallHandler(tls)
        // The relay drops its connection; the app chooses its route again
        // (lib/hub/routed_hub.dart).
        network = NetworkWatch(this) {
            tls.networkChanged()
            channel.invokeMethod("networkChanged", null)
        }.also { it.start() }
    }

    // singleTop: a shortcut tapped while the app is open arrives here.
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        shortcuts?.opened(intent)
    }

    override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
        shortcuts = null
        network?.stop()
        network = null
        super.cleanUpFlutterEngine(flutterEngine)
    }
}
