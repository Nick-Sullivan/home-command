package com.homecommand.app

import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

class MainActivity : FlutterActivity() {
    private var network: NetworkWatch? = null

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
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

    override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
        network?.stop()
        network = null
        super.cleanUpFlutterEngine(flutterEngine)
    }
}
