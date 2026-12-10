import 'dart:async';

import 'package:flutter/foundation.dart';

import '../hub/hub.dart';

/// The lights while their screen is open: polls the hub (they also change
/// from the Kasa app and the plugs' own schedules), and switches them.
class LightsController extends ChangeNotifier {
  LightsController(this._hub, {this.pollEvery = const Duration(seconds: 3)});

  final Hub _hub;
  final Duration pollEvery;
  Timer? _timer;
  bool _disposed = false;

  List<Light>? _lights;
  String? _error;
  final _switching = <String, bool>{};

  /// `null` until the first reply.
  List<Light>? get lights => _lights;

  /// Why the last read failed, if it did.
  String? get error => _error;

  /// Where the light called [name] is being switched to, while it is.
  bool? switchingTo(String name) => _switching[name];

  /// Starts polling.
  void start() {
    refresh();
    _timer ??= Timer.periodic(pollEvery, (_) => refresh());
  }

  Future<void> refresh() async {
    try {
      _lights = await _hub.lights();
      _error = null;
    } on HubException catch (e) {
      _error = e.message;
    }
    _notify();
  }

  /// Switches [light]; returns why it failed, or null.
  Future<String?> switchLight(Light light, {required bool on}) async {
    if (_switching.containsKey(light.name)) return null;
    _switching[light.name] = on;
    _notify();
    try {
      final now = await _hub.switchLight(light.name, on: on);
      _lights = [
        for (final l in _lights ?? const <Light>[])
          l.name == now.name ? now : l,
      ];
      return null;
    } on HubException catch (e) {
      return e.message;
    } finally {
      _switching.remove(light.name);
      _notify();
    }
  }

  void _notify() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    super.dispose();
  }
}
