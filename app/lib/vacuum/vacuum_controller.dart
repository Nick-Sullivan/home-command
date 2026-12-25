import 'dart:async';

import 'package:flutter/foundation.dart';

import '../hub/hub.dart';

/// The vacuum while its screen is open: polls the hub.
class VacuumController extends ChangeNotifier {
  VacuumController(this._hub, {this.pollEvery = const Duration(seconds: 3)});

  final Hub _hub;
  final Duration pollEvery;
  Timer? _timer;
  bool _disposed = false;

  Vacuum? _vacuum;
  String? _error;

  /// `null` until the first reply.
  Vacuum? get vacuum => _vacuum;

  /// Why the last read failed, if it did.
  String? get error => _error;

  /// Starts polling.
  void start() {
    refresh();
    _timer ??= Timer.periodic(pollEvery, (_) => refresh());
  }

  Future<void> refresh() async {
    try {
      _vacuum = await _hub.vacuum();
      _error = null;
    } on HubException catch (e) {
      _error = e.message;
    }
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    super.dispose();
  }
}
