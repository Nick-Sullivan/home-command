import 'dart:async';

import 'package:flutter/foundation.dart';

import '../hub/hub.dart';

/// The garage door while its screen is open: polls the hub for its state
/// (more often while the door moves or the hub is out of reach), and moves
/// it. Only one move at a time.
class GarageDoorController extends ChangeNotifier {
  GarageDoorController(
    this._hub, {
    this.pollEvery = const Duration(seconds: 3),
    this.pollWhileMoving = const Duration(seconds: 1),
    this.reconnectFor = const Duration(seconds: 10),
  });

  final Hub _hub;
  final Duration pollEvery;
  final Duration pollWhileMoving;

  /// How long the hub can be out of reach before it's an error: the phone
  /// changing network takes a few seconds.
  final Duration reconnectFor;

  Timer? _timer;
  bool _started = false;
  bool _disposed = false;

  GarageDoor? _door;

  /// What the hub said was wrong with the last read.
  String? _readError;

  /// Why the last move failed; until the next one, or the door moves.
  String? _moveError;

  /// Runs from the first read the hub didn't answer.
  Timer? _reconnecting;

  /// The press being sent or followed, and where to.
  Press? _press;
  DoorPosition? _movingTo;

  /// The hub has [_press].
  bool _received = false;

  /// So has the opener.
  bool _sent = false;

  /// Sending it ended without an answer: the state will say if it arrived.
  bool _unanswered = false;

  /// Runs while [_press] could still arrive.
  Timer? _pressLasts;

  /// Reads are numbered as they're asked. One that comes back after a later
  /// one, or after a move's reply, is out of date.
  int _asked = 0;
  int _latest = 0;

  /// `null` until the first reply.
  GarageDoor? get door => _door;

  /// What's wrong, if anything.
  String? get error =>
      _readError ??
      (_reconnecting?.isActive == false ? 'No connection' : _moveError);

  /// Out of reach, but only just.
  bool get reconnecting =>
      error == null && (_reconnecting != null || _unanswered);

  /// Where it's being moved to, while a move is running.
  DoorPosition? get movingTo => _busy ? _movingTo : null;

  /// Whether that move hasn't reached the opener yet.
  bool get sending => _busy && !_sent;

  /// A press that got no answer blocks the next only while it could still
  /// arrive.
  bool get _busy =>
      _press != null && !(_unanswered && !(_pressLasts?.isActive ?? false));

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
    final soon =
        _press != null ||
        _reconnecting != null ||
        (_door?.position.moving ?? false);
    _timer = Timer(soon ? pollWhileMoving : pollEvery, _poll);
  }

  Future<void> _refresh() async {
    // An older hub answers a move once it's over; until then there's
    // nothing to follow.
    if (_press != null && !(_door?.knowsPresses ?? false)) return;
    final read = ++_asked;
    final press = _press;
    final tooLate = !(_pressLasts?.isActive ?? false);
    try {
      final door = await _hub.garageDoor();
      if (_disposed || read <= _latest) return;
      _latest = read;
      _show(door);
      // Asked after the press could no longer arrive, and it hasn't.
      if (press != null && press == _press && _unanswered && tooLate) {
        _finish('Not sent');
      }
    } on HubUnreachableException {
      if (_disposed || read <= _latest) return;
      _readError = null;
      _reconnecting ??= Timer(reconnectFor, _notify);
    } on HubException catch (e) {
      if (_disposed || read <= _latest) return;
      _latest = read;
      _connected();
      _readError = e.message;
    }
    _notify();
  }

  void _connected() {
    _reconnecting?.cancel();
    _reconnecting = null;
    _readError = null;
  }

  /// Takes in the hub's [door], and how the press is going.
  void _show(GarageDoor door) {
    _connected();
    if (door.position != _door?.position) _moveError = null;
    _door = door;
    final press = _press;
    if (press == null) return;
    final move = door.move;
    if (move == null || move.id != press.id) {
      // It had it, and has forgotten: the hub restarted.
      if (_received) _finish();
      return;
    }
    _received = true;
    _unanswered = false;
    switch (move.step) {
      case MoveStep.sending:
        break;
      case MoveStep.moving:
        _sent = true;
      case MoveStep.done:
        _finish();
      case MoveStep.failed:
        _finish(move.error);
    }
  }

  /// The press is over.
  void _finish([String? error]) {
    _press = null;
    _movingTo = null;
    _received = _sent = _unanswered = false;
    _pressLasts?.cancel();
    _moveError = error;
  }

  /// Sends one open or close. Errors end up in [error].
  Future<void> move(DoorPosition to) async {
    if (_busy) return;
    _finish();
    final press = _press = Press.now();
    _movingTo = to;
    // An older hub can't tell sent from moving.
    _sent = !(_door?.knowsPresses ?? false);
    _pressLasts = Timer(Press.lasts, _notify);
    _notify();
    _scheduleNext();
    try {
      final door = await _hub.moveGarageDoor(to, press);
      if (_disposed || press != _press) return;
      _latest = _asked;
      _show(door);
      if (!door.knowsPresses) _finish();
    } on HubUnreachableException catch (e) {
      if (_disposed || press != _press) return;
      if (!(_door?.knowsPresses ?? false)) {
        _finish(e.message);
      } else if (!_received) {
        _unanswered = true;
      }
    } on HubException catch (e) {
      if (_disposed || press != _press) return;
      _finish(e.message);
    }
    _notify();
    // The reply may say it's still moving: poll sooner.
    if (_started) _scheduleNext();
  }

  void _notify() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    _reconnecting?.cancel();
    _pressLasts?.cancel();
    super.dispose();
  }
}
