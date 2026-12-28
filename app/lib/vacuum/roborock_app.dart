import 'package:flutter/services.dart';

const _channel = MethodChannel('homecommand/apps');

/// Opens the Roborock app (`AppChannel.kt`), on the vacuum with this [duid]
/// (its map and controls) if there is one. False if it isn't installed.
Future<bool> openRoborockApp(String? duid) async =>
    await _channel.invokeMethod<bool>('openRoborock', duid) ?? false;
