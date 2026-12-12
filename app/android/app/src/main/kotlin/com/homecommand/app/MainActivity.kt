package com.homecommand.app

import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

class MainActivity : FlutterActivity() {
    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        val tls = HubTls()
        tls.startLink = intent?.dataString
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, HubTls.CHANNEL)
            .setMethodCallHandler(tls)
    }
}
