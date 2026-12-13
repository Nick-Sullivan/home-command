import 'dart:async';

import 'package:flutter/foundation.dart';

import '../settings/app_settings.dart';
import 'http_hub.dart';
import 'hub.dart';
import 'hub_tls.dart';

/// Makes the hub at an address; [unreachable] is what it says when it
/// can't connect.
typedef HubMaker = HttpHub Function(String address, {String? unreachable});

/// The paired hub, reached the best way there is right now: straight at
/// its home-network address when it answers there, otherwise through its
/// relay (AWS IoT Core). Both ways use the same end-to-end TLS with the
/// phone's certificate; the relay only carries it.
///
/// While at home it asks the hub for its relay (`GET /api/hub`) and keeps
/// it in [AppSettings], so the phone can reach the hub once it leaves.
///
/// Pairing and [isUp] only ever use the home address.
class RoutedHub implements Hub {
  /// The hub at home [address], whose CA is [pin]. [hubAt] makes the hub
  /// at an address (the home one, or the relay's local one); tests swap it.
  factory RoutedHub({
    required String address,
    required String pin,
    required AppSettings settings,
    required Relay relay,
    HubMaker? hubAt,
  }) {
    final make =
        hubAt ??
        (a, {unreachable}) => HttpHub(a, pin: pin, unreachable: unreachable);
    return RoutedHub._(make(address), pin, settings, relay, make);
  }

  RoutedHub._(this._home, this.pin, this.settings, this.relay, this._hubAt) {
    // Choose now, so the first screen doesn't wait for it and, at home,
    // the relay is learned even if nothing is opened.
    unawaited(_choose().then<void>((_) {}, onError: (Object _) {}));
  }

  final String pin;
  final AppSettings settings;
  final Relay relay;
  final HubMaker _hubAt;
  final HttpHub _home;

  /// How long the home address gets to answer before the relay is tried.
  static const homeTimeout = Duration(milliseconds: 1500);

  /// How long a choice of route holds before it's checked again.
  static const recheck = Duration(seconds: 30);

  HttpHub? _route;
  DateTime? _chosenAt;
  bool _askedForRelay = false;

  /// Whether the last request went through the relay; for tests and logs.
  bool get viaRelay => _route != null && _route != _home;

  /// A choice already being made; callers meanwhile share it.
  Future<HttpHub>? _choosing;

  Future<HttpHub> _choose() {
    final chosen = _route;
    final at = _chosenAt;
    if (chosen != null &&
        at != null &&
        DateTime.now().difference(at) < recheck) {
      return Future.value(chosen);
    }
    return _choosing ??= _chooseNow().whenComplete(() => _choosing = null);
  }

  Future<HttpHub> _chooseNow() async {
    final clock = Stopwatch()..start();
    final atHome = await _home.isUp().timeout(
      homeTimeout,
      onTimeout: () => false,
    );
    final homeChecked = clock.elapsedMilliseconds;
    final HttpHub route;
    if (atHome) {
      route = _home;
      _learnRelay();
    } else if (settings.relay case final r?) {
      final address = await relay.address(
        endpoint: r.endpoint,
        hubId: r.hubId,
        pin: pin,
      );
      route = _hubAt(
        address,
        unreachable: "Can't reach the hub through the relay.",
      );
    } else {
      // No relay known: fail as before, at the home address.
      route = _home;
    }
    _route = route;
    _chosenAt = DateTime.now();
    debugPrint(
      'hub route: ${route == _home ? 'home' : 'relay'} in '
      '${clock.elapsedMilliseconds} ms (home checked in $homeChecked ms)',
    );
    return route;
  }

  /// Asks the hub at home for its relay, once.
  void _learnRelay() {
    if (_askedForRelay) return;
    _askedForRelay = true;
    unawaited(
      _home
          .hubInfo()
          .then(
            (info) => settings.setRelay(hubId: info.id, endpoint: info.relay),
          )
          .catchError((Object _) {
            // An older hub without /api/hub; try again next time.
            _askedForRelay = false;
          }),
    );
  }

  /// Runs [request] on the chosen route. If the hub can't be reached that
  /// way, the route is chosen again next time and, for a [retry]able
  /// request (one that only reads), at once.
  Future<T> _use<T>(
    Future<T> Function(HttpHub hub) request, {
    bool retry = false,
  }) async {
    final hub = await _choose();
    try {
      return await request(hub);
    } on HubUnreachableException {
      _route = null;
      if (!retry) rethrow;
      final again = await _choose();
      if (again == hub) rethrow;
      return request(again);
    }
  }

  @override
  Future<bool> isUp() => _home.isUp();

  @override
  Future<void> pair(String code) => _home.pair(code);

  @override
  Future<List<Camera>> cameras() => _use((h) => h.cameras(), retry: true);

  @override
  Future<SessionDescription> answer(String camera, SessionDescription offer) =>
      _use((h) => h.answer(camera, offer));

  @override
  Future<GarageDoor> garageDoor() => _use((h) => h.garageDoor(), retry: true);

  // Commands are never retried: one press, at most one command.
  @override
  Future<GarageDoor> moveGarageDoor(DoorPosition to) =>
      _use((h) => h.moveGarageDoor(to));

  @override
  Future<List<Light>> lights() => _use((h) => h.lights(), retry: true);

  @override
  Future<Light> switchLight(String name, {required bool on}) =>
      _use((h) => h.switchLight(name, on: on));
}
