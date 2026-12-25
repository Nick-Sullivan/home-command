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
  /// Each of [networkChanges] means the phone changed network, so the
  /// route is chosen again at once, and every [retryAfterChange] after
  /// that while neither way reaches the hub ([retriesAfterChange] times).
  factory RoutedHub({
    required String address,
    required String pin,
    required AppSettings settings,
    required Relay relay,
    HubMaker? hubAt,
    Stream<void>? networkChanges,
    Duration retryAfterChange = const Duration(seconds: 3),
    Duration resendAfter = const Duration(seconds: 2),
    Duration resendFor = const Duration(seconds: 10),
  }) {
    final make =
        hubAt ??
        (a, {unreachable}) => HttpHub(a, pin: pin, unreachable: unreachable);
    return RoutedHub._(
      make(address),
      pin,
      settings,
      relay,
      make,
      retryAfterChange,
      resendAfter,
      resendFor,
    ).._listen(networkChanges);
  }

  RoutedHub._(
    this._home,
    this.pin,
    this.settings,
    this.relay,
    this._hubAt,
    this._retryAfterChange,
    this._resendAfter,
    this._resendFor,
  ) {
    // Choose now, so the first screen doesn't wait for it and, at home,
    // the relay is learned even if nothing is opened.
    _chooseSoon();
  }

  void _chooseSoon() =>
      unawaited(_choose().then<void>((_) {}, onError: (Object _) {}));

  void _listen(Stream<void>? networkChanges) =>
      networkChanges?.listen((_) => networkChanged());

  /// The phone changed network: home may now answer, or no longer. Forget
  /// the route, and a choice still being made on the old network, and
  /// choose again now rather than at the next request.
  void networkChanged() {
    _route = null;
    _chosenAt = null;
    _choosing = null;
    _generation++;
    for (final waiting in _waiting.toList()) {
      if (!waiting.isCompleted) {
        waiting.completeError(
          const HubUnreachableException('The network changed.'),
        );
      }
    }
    _settle(_generation, retriesAfterChange);
  }

  /// How many more times the route is chosen after a network change when
  /// neither way reaches the hub.
  static const retriesAfterChange = 3;
  final Duration _retryAfterChange;

  /// Chooses the route, and again shortly if the hub can't be reached
  /// either way: Android reports a new network before it fully works (with
  /// PIA coming up, its DNS lagged by seconds), and otherwise nothing would
  /// try again until the next request.
  void _settle(int generation, int retries) {
    unawaited(
      _choose().then<void>(
        (_) {},
        onError: (Object _) {
          if (retries == 0 || generation != _generation) return;
          Timer(_retryAfterChange, () {
            if (generation == _generation) _settle(generation, retries - 1);
          });
        },
      ),
    );
  }

  /// Bumped by [networkChanged], so a choice made on the old network isn't
  /// kept.
  int _generation = 0;

  /// Completed with an error by [networkChanged], for whoever is waiting on
  /// a reply that may never come over the old network.
  final _waiting = <Completer<Object?>>{};

  /// [reply], or a [HubUnreachableException] as soon as the network changes.
  Future<T> _orChange<T>(Future<T> reply) async {
    final change = Completer<T>();
    _waiting.add(change);
    try {
      return await Future.any([reply, change.future]);
    } finally {
      _waiting.remove(change);
    }
  }

  /// A garage door press with no reply is sent again this often...
  final Duration _resendAfter;

  /// ...for this long.
  final Duration _resendFor;

  /// Whether the hub said it runs each press once.
  bool _knowsPresses = false;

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
    if (_choosing case final choosing?) return choosing;
    late final Future<HttpHub> choosing;
    choosing = _chooseNow().whenComplete(() {
      if (identical(_choosing, choosing)) _choosing = null;
    });
    return _choosing = choosing;
  }

  Future<HttpHub> _chooseNow() async {
    final generation = _generation;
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
    debugPrint(
      'hub route: ${route == _home ? 'home' : 'relay'} in '
      '${clock.elapsedMilliseconds} ms (home checked in $homeChecked ms)',
    );
    // A choice from before the network changed still answers whoever
    // waited on it, but isn't kept.
    if (generation == _generation) {
      _route = route;
      _chosenAt = DateTime.now();
      if (route != _home) _warm(route);
    }
    return route;
  }

  /// Sets up the end-to-end TLS through the relay now (about a second),
  /// while the Home screen shows, so the first tap reuses the connection.
  /// The hub closes an idle relay session after 30 s.
  void _warm(HttpHub route) {
    final clock = Stopwatch()..start();
    unawaited(
      route.isUp().then(
        (up) => debugPrint(
          'hub route: relay ${up ? 'warmed' : 'not answering'} in '
          '${clock.elapsedMilliseconds} ms',
        ),
      ),
    );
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

  /// Runs [request] on the chosen route, once. If the hub can't be reached
  /// that way, the route is chosen again next time.
  Future<T> _once<T>(Future<T> Function(HttpHub hub) request) async {
    final hub = await _choose();
    try {
      return await request(hub);
    } on HubUnreachableException {
      _route = null;
      rethrow;
    }
  }

  /// Runs a [request] that only reads. If the hub can't be reached it's
  /// asked again the other way, once; and whenever the network changes
  /// meanwhile, at once.
  Future<T> _read<T>(Future<T> Function(HttpHub hub) request) async {
    var askedAgain = false;
    while (true) {
      final generation = _generation;
      HttpHub? hub;
      try {
        return await _orChange(
          _choose().then((chosen) {
            hub = chosen;
            return request(chosen);
          }),
        );
      } on HubUnreachableException {
        if (generation != _generation) continue;
        _route = null;
        // Neither way reaches it.
        if (hub == null || askedAgain) rethrow;
        if (await _choose() == hub) rethrow;
        askedAgain = true;
      }
    }
  }

  /// Sends a [request] that the hub runs once however often it's sent: again
  /// by whichever way works then, when it fails, the network changes or no
  /// reply comes. Copies already sent stay out; the first reply wins, and
  /// only the hub's own refusal ends it early.
  Future<T> _untilAnswered<T>(Future<T> Function(HttpHub hub) request) {
    final answer = Completer<T>();
    var failure = const HubUnreachableException("Can't reach the hub.");
    var copies = 0;

    Future<void> send() async {
      final copy = ++copies;
      HttpHub? hub;
      try {
        hub = await _choose();
        // Answered meanwhile, or a later copy waited for the same route.
        if (answer.isCompleted || copy != copies) return;
        debugPrint('press: copy $copy by ${hub == _home ? 'home' : 'relay'}');
        final reply = await request(hub);
        if (answer.isCompleted) return;
        debugPrint('press: copy $copy answered');
        answer.complete(reply);
      } on HubUnreachableException catch (e) {
        failure = e;
        if (hub == null || _route == hub) _route = null;
        rethrow;
      } catch (e, stack) {
        if (!answer.isCompleted) answer.completeError(e, stack);
      }
    }

    Future<void> keepSending() async {
      final clock = Stopwatch()..start();
      while (!answer.isCompleted && clock.elapsed < _resendFor) {
        final left = _resendFor - clock.elapsed;
        final generation = _generation;
        try {
          await _orChange(
            send(),
          ).timeout(left < _resendAfter ? left : _resendAfter);
        } on TimeoutException {
          // Nothing came back: check the route again.
          _route = null;
        } on HubUnreachableException {
          // Straight away on a new network, else not in a tight loop.
          if (generation == _generation) {
            await Future<void>.delayed(_resendAfter ~/ 4);
          }
        }
      }
      if (!answer.isCompleted) answer.completeError(failure);
    }

    unawaited(keepSending());
    return answer.future;
  }

  @override
  Future<bool> isUp() => _home.isUp();

  @override
  Future<void> pair(String code) => _home.pair(code);

  @override
  Future<List<Camera>> cameras() => _read((h) => h.cameras());

  @override
  Future<SessionDescription> answer(String camera, SessionDescription offer) =>
      _once((h) => h.answer(camera, offer));

  @override
  Future<GarageDoor> garageDoor() async {
    final door = await _read((h) => h.garageDoor());
    _knowsPresses = door.knowsPresses;
    return door;
  }

  // One press, at most one command: it's only sent again to a hub that
  // knows it by its ID.
  @override
  Future<GarageDoor> moveGarageDoor(DoorPosition to, Press press) =>
      _knowsPresses
      ? _untilAnswered((h) => h.moveGarageDoor(to, press))
      : _once((h) => h.moveGarageDoor(to, press));

  @override
  Future<Vacuum> vacuum() => _read((h) => h.vacuum());

  @override
  Future<List<Light>> lights() => _read((h) => h.lights());

  @override
  Future<Light> switchLight(String name, {required bool on}) =>
      _once((h) => h.switchLight(name, on: on));
}
