import 'dart:async';

import 'package:flutter/foundation.dart';

import '../hub/hub.dart';

/// The garage door while its screen is open: polls the hub for its state
/// (more often while the door moves), and moves it. Only one move at a
/// time.
class GarageDoorController extends ChangeNotifier {
  GarageDoorController(
    this._hub, {
    this.pollEvery = const Duration(seconds: 3),
    this.pollWhileMoving = const Duration(seconds: 1),
  });

  final Hub _hub;
  final Duration pollEvery;
  final Duration pollWhileMoving;
  Timer? _timer;
  bool _started = false;
  bool _disposed = false;

  GarageDoor? _door;
  String? _error;
  DoorPosition? _movingTo;

  /// `null` until the first reply.
  GarageDoor? get door => _door;

  /// Why the last read or move failed, if it did.
  String? get error => _error;

  /// Where it's being moved to, while a move is running.
  DoorPosition? get movingTo => _movingTo;

  /// Starts polling.
  void start() {
    if (_started) return;
    _started = true;
    _poll();
  }

  Future<void> _poll() async {
    await _refresh();
    _scheduleNext();
  }

  void _scheduleNext() {
    if (_disposed) return;
    _timer?.cancel();
    final moving = _door?.position.moving ?? false;
    _timer = Timer(moving ? pollWhileMoving : pollEvery, _poll);
  }

  Future<void> _refresh() async {
    // A move's reply is newer than any poll that crosses it.
    if (_movingTo != null) return;
    try {
      final door = await _hub.garageDoor();
      if (_movingTo != null) return;
      _door = door;
      _error = null;
    } on HubException catch (e) {
      _error = e.message;
    }
    _notify();
  }

  /// Sends one open or close. Errors end up in [error].
  Future<void> move(DoorPosition to) async {
    if (_movingTo != null) return;
    _movingTo = to;
    _error = null;
    _notify();
    try {
      _door = await _hub.moveGarageDoor(to);
    } on HubException catch (e) {
      _error = e.message;
    } finally {
      _movingTo = null;
      _notify();
      // The reply may say it's still moving: poll sooner.
      if (_started) _scheduleNext();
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
