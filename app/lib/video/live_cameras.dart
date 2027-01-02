import 'dart:async';

import 'package:flutter/foundation.dart';

import '../hub/hub.dart';
import 'stream_player.dart';

/// The hub's cameras, with one player each that every screen shares: they
/// connect once, as the app starts, and stay connected, so changing screens
/// never reconnects. Tells its listeners when the list or any player's state
/// changes.
class LiveCameras extends ChangeNotifier {
  LiveCameras(this._hub, this._playerFor);

  final Hub _hub;
  final StreamPlayerFactory _playerFor;
  final _players = <String, StreamPlayer>{};
  List<Camera>? _list;
  String? _error;
  bool _disposed = false;

  /// How long the app can be out of sight before the videos stop. They'd use
  /// data for nobody; but a quick look at another app shouldn't reconnect.
  static const stopAfter = Duration(seconds: 30);
  Timer? _stopping;
  bool _stopped = false;

  /// Null until the hub has said.
  List<Camera>? get list => _list;

  /// Why there's no [list], fit to show.
  String? get error => _error;

  /// Whether every camera has a picture, or has failed.
  bool get ready => _list == null
      ? _error != null
      : _players.values.every((p) => p.state != StreamState.connecting);

  /// A live camera's player.
  StreamPlayer? operator [](String camera) => _players[camera];

  /// Asks the hub for the cameras. Keeps the players of those still live,
  /// starts ones for newly live cameras, and stops the rest. Returns what went
  /// wrong, if anything; a list from before is kept.
  Future<String?> load() async {
    try {
      final cameras = await _hub.cameras();
      if (_disposed) return null;
      final live = {
        for (final c in cameras)
          if (c.live) c.name,
      };
      _players.removeWhere((name, player) {
        if (live.contains(name)) return false;
        player.dispose();
        return true;
      });
      live.forEach(_add);
      _list = cameras;
      _error = null;
      notifyListeners();
      return null;
    } on HubException catch (e) {
      if (_disposed) return null;
      if (_list == null) _error = e.message;
      notifyListeners();
      return e.message;
    }
  }

  StreamPlayer _add(String camera) => _players.putIfAbsent(camera, () {
    final player = _playerFor(_hub, camera)..addListener(notifyListeners);
    if (!_stopped) player.start();
    return player;
  });

  /// [camera]'s player, for a screen that's opening: tried again if it failed
  /// while nobody was looking.
  StreamPlayer open(String camera) {
    final player = _add(camera);
    if (player.state == StreamState.failed) player.start();
    return player;
  }

  /// [open]s every camera.
  void openAll() => _players.keys.toList().forEach(open);

  /// The app has gone out of sight.
  void hidden() {
    _stopping?.cancel();
    _stopping = Timer(stopAfter, _stop);
  }

  void _stop() {
    _stopped = true;
    for (final player in _players.values) {
      player.stop();
    }
  }

  /// The app is back.
  void shown() {
    _stopping?.cancel();
    if (!_stopped) return openAll();
    _stopped = false;
    for (final player in _players.values) {
      player.start();
    }
  }

  @override
  void dispose() {
    _disposed = true;
    _stopping?.cancel();
    for (final player in _players.values) {
      player.dispose();
    }
    super.dispose();
  }
}
