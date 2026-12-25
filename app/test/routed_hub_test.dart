import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:home_command/hub/http_hub.dart';
import 'package:home_command/hub/hub.dart';
import 'package:home_command/hub/hub_tls.dart';
import 'package:home_command/hub/routed_hub.dart';
import 'package:home_command/settings/app_settings.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

const _home = '192.168.1.10:8443';
const _relayPort = '127.0.0.1:40000';

/// Stands in for the Kotlin relay: a fixed local address, and what it was
/// asked.
class _FakeRelay implements Relay {
  final asked = <({String endpoint, String hubId, String pin})>[];
  bool up = true;

  @override
  Future<String> address({
    required String endpoint,
    required String hubId,
    required String pin,
  }) async {
    asked.add((endpoint: endpoint, hubId: hubId, pin: pin));
    if (!up) {
      throw const HubUnreachableException(
        "Can't reach the hub through the relay.",
      );
    }
    return _relayPort;
  }
}

/// A relay whose address comes when the test says.
class _SlowRelay implements Relay {
  final answer = Completer<String>();

  @override
  Future<String> address({
    required String endpoint,
    required String hubId,
    required String pin,
  }) => answer.future;
}

/// The hub, at home and through the relay: [homeUp] says whether the home
/// address answers. Records every request as `<host:port> <method> <path>`.
class _Network {
  bool homeUp = true;
  final requests = <String>[];

  http.Response _answer(http.Request req) => switch (req.url.path) {
    '/api/health' => http.Response('{"ok":true}', 200),
    '/api/hub' => http.Response(
      '{"id":"0123456789abcdef","relay":"example-ats.iot.ap-southeast-2.amazonaws.com"}',
      200,
    ),
    '/api/lights' => http.Response(
      '[{"name":"driveway_lights","on":true,"online":true}]',
      200,
    ),
    '/api/vacuum' => http.Response(
      '{"name":"vacuum","online":true,"state":"docked","battery":100}',
      200,
    ),
    '/api/garage-door' when req.method == 'POST' && refusal != null =>
      http.Response('{"error":"$refusal"}', 409),
    '/api/garage-door' => http.Response(
      '{"name":"garage_door","state":"closed","online":true'
      '${knowsPresses ? ',"move":null' : ''}}',
      200,
    ),
    _ => http.Response('{"error":"no"}', 404),
  };

  /// Whether the hub runs each press once; an older one doesn't.
  bool knowsPresses = true;

  /// If set, the hub refuses to move the door, with this.
  String? refusal;

  /// Each copy of a press: where it went, its ID and its time.
  final copies = <({String at, String? id, String? sentAt})>[];

  /// Addresses that take a request and never reply (the network it came
  /// over has gone), except to say the hub is up.
  final silent = <String>{};

  /// What silent requests wait on.
  final late = <Completer<void>>[];

  /// Whether the relay's local port has gone (its connection dropped).
  bool relayGone = false;

  Future<http.Response> handle(http.Request req) async {
    final at = '${req.url.host}:${req.url.port}';
    requests.add('$at ${req.method} ${req.url.path}');
    if ((at == _home && !homeUp) || (at == _relayPort && relayGone)) {
      throw http.ClientException('connection failed', req.url);
    }
    if (req.method == 'POST') {
      copies.add((
        at: at,
        id: req.headers['X-Command-Id'],
        sentAt: req.headers['X-Sent-At'],
      ));
    }
    if (silent.contains(at) && req.url.path != '/api/health') {
      final reply = Completer<void>();
      late.add(reply);
      await reply.future;
    }
    return _answer(req);
  }

  late final client = MockClient(handle);

  HttpHub hubAt(String address, {String? unreachable}) =>
      HttpHub(address, pin: 'pin', client: client, unreachable: unreachable);
}

Future<AppSettings> _settings([Map<String, Object> saved = const {}]) async {
  SharedPreferences.setMockInitialValues(saved);
  return AppSettings.open();
}

const _withRelay = {
  'hubAddress': _home,
  'hubPin': 'pin',
  'hubId': '0123456789abcdef',
  'hubRelay': 'example-ats.iot.ap-southeast-2.amazonaws.com',
};

RoutedHub _routed(_Network net, AppSettings settings, _FakeRelay relay) =>
    RoutedHub(
      address: _home,
      pin: 'pin',
      settings: settings,
      relay: relay,
      hubAt: net.hubAt,
    );

void main() {
  test('at home it goes straight to the hub and learns its relay', () async {
    final net = _Network();
    final settings = await _settings({'hubAddress': _home, 'hubPin': 'pin'});
    final relay = _FakeRelay();
    final hub = _routed(net, settings, relay);

    expect((await hub.lights()).single.name, 'driveway_lights');
    expect(hub.viaRelay, isFalse);
    expect(relay.asked, isEmpty);
    await pumpEventQueue();
    expect(settings.relay, (
      hubId: '0123456789abcdef',
      endpoint: 'example-ats.iot.ap-southeast-2.amazonaws.com',
    ));
    expect(net.requests, contains('$_home GET /api/hub'));
  });

  test('away, it goes through the relay it learned', () async {
    final net = _Network()..homeUp = false;
    final relay = _FakeRelay();
    final hub = _routed(net, await _settings(_withRelay), relay);

    expect((await hub.garageDoor()).name, 'garage_door');
    expect(hub.viaRelay, isTrue);
    expect(relay.asked.single, (
      endpoint: 'example-ats.iot.ap-southeast-2.amazonaws.com',
      hubId: '0123456789abcdef',
      pin: 'pin',
    ));
    expect(net.requests.last, '$_relayPort GET /api/garage-door');
  });

  test('the vacuum is read by home or the relay', () async {
    for (final (homeUp, at) in [(true, _home), (false, _relayPort)]) {
      final net = _Network()..homeUp = homeUp;
      final hub = _routed(net, await _settings(_withRelay), _FakeRelay());
      expect((await hub.vacuum()).state, 'docked');
      expect(net.requests, contains('$at GET /api/vacuum'));
    }
  });

  test('away with no relay known, it says it can\'t reach home', () async {
    final net = _Network()..homeUp = false;
    final hub = _routed(net, await _settings(), _FakeRelay());
    await expectLater(
      hub.lights(),
      throwsA(
        isA<HubUnreachableException>().having(
          (e) => e.message,
          'message',
          "Can't reach the hub at $_home.",
        ),
      ),
    );
  });

  test('a relay that can\'t be reached says so', () async {
    final net = _Network()..homeUp = false;
    final relay = _FakeRelay()..up = false;
    final hub = _routed(net, await _settings(_withRelay), relay);
    await expectLater(
      hub.lights(),
      throwsA(
        isA<HubUnreachableException>().having(
          (e) => e.message,
          'message',
          "Can't reach the hub through the relay.",
        ),
      ),
    );
  });

  test('a read that loses its route tries the other one at once', () async {
    final net = _Network()..homeUp = false;
    final hub = _routed(net, await _settings(_withRelay), _FakeRelay());
    await hub.lights();
    expect(hub.viaRelay, isTrue);

    // Back home, and the relay's connection has dropped.
    net
      ..homeUp = true
      ..relayGone = true;
    expect((await hub.lights()).single.name, 'driveway_lights');
    expect(hub.viaRelay, isFalse);
    expect(net.requests.last, '$_home GET /api/lights');
  });

  test('with an older hub, a press that loses its route is never sent '
      'again', () async {
    final net = _Network()
      ..homeUp = false
      ..knowsPresses = false;
    final hub = _routed(net, await _settings(_withRelay), _FakeRelay());
    await hub.garageDoor(); // the relay is chosen
    net
      ..homeUp = true
      ..relayGone = true;
    await expectLater(
      hub.moveGarageDoor(DoorPosition.closed, Press.now()),
      throwsA(isA<HubUnreachableException>()),
    );
    final commands = net.requests.where(
      (r) => r.endsWith('POST /api/garage-door'),
    );
    expect(commands, hasLength(1));
    // The next request chooses again, and finds home.
    await hub.garageDoor();
    expect(hub.viaRelay, isFalse);
  });

  group('a press', () {
    final press = Press.now();
    late _Network net;
    late _FakeRelay relay;
    late StreamController<void> changes;

    /// Away, on the relay, with a hub that knows presses.
    Future<RoutedHub> away({
      Duration resendAfter = const Duration(milliseconds: 100),
      Duration resendFor = const Duration(milliseconds: 500),
    }) async {
      net = _Network()..homeUp = false;
      relay = _FakeRelay();
      changes = StreamController<void>();
      final hub = RoutedHub(
        address: _home,
        pin: 'pin',
        settings: await _settings(_withRelay),
        relay: relay,
        hubAt: net.hubAt,
        networkChanges: changes.stream,
        resendAfter: resendAfter,
        resendFor: resendFor,
      );
      await hub.garageDoor();
      expect(hub.viaRelay, isTrue);
      return hub;
    }

    test('that gets its reply is sent once', () async {
      final hub = await away();
      await hub.moveGarageDoor(DoorPosition.open, press);
      await Future<void>.delayed(const Duration(milliseconds: 300));
      expect(net.copies, hasLength(1));
    });

    test('that loses its route is sent again the other way, the same '
        'press', () async {
      final hub = await away();
      net
        ..silent.add(_relayPort)
        ..homeUp = true;
      await hub.moveGarageDoor(DoorPosition.open, press);
      final sentAt = '${press.at.millisecondsSinceEpoch}';
      expect(net.copies, [
        (at: _relayPort, id: press.id, sentAt: sentAt),
        (at: _home, id: press.id, sentAt: sentAt),
      ]);
    });

    test('goes again at once when the network changes', () async {
      // Without the change it would wait a minute.
      final hub = await away(
        resendAfter: const Duration(minutes: 1),
        resendFor: const Duration(minutes: 5),
      );
      net.silent.add(_relayPort);
      final moved = hub.moveGarageDoor(DoorPosition.open, press);
      await pumpEventQueue();
      expect(net.copies.map((c) => c.at), [_relayPort]);
      net.homeUp = true;
      changes.add(null);
      await moved.timeout(const Duration(seconds: 2));
      expect(net.copies.map((c) => c.at), [_relayPort, _home]);
    });

    test('takes a late reply to an earlier copy, straight away', () async {
      final hub = await away(
        resendAfter: const Duration(milliseconds: 300),
        resendFor: const Duration(minutes: 5),
      );
      net.silent.add(_relayPort);
      final moved = hub.moveGarageDoor(DoorPosition.open, press);
      await Future<void>.delayed(const Duration(milliseconds: 400));
      expect(net.copies, hasLength(2));
      net.late.first.complete();
      // Not once the second copy's wait is over.
      await moved.timeout(const Duration(milliseconds: 100));
      await Future<void>.delayed(const Duration(milliseconds: 500));
      expect(net.copies, hasLength(2));
    });

    test('is given up on after a while', () async {
      final hub = await away();
      net.relayGone = true;
      relay.up = false;
      final clock = Stopwatch()..start();
      await expectLater(
        hub.moveGarageDoor(DoorPosition.open, press),
        throwsA(isA<HubUnreachableException>()),
      );
      expect(clock.elapsedMilliseconds, inInclusiveRange(450, 1500));
      // Not sent late, once there's a way again.
      net
        ..homeUp = true
        ..copies.clear();
      changes.add(null);
      await Future<void>.delayed(const Duration(milliseconds: 300));
      expect(net.copies, isEmpty);
    });

    test('the hub refuses is not sent again', () async {
      final hub = await away();
      net.refusal = 'The door is already moving.';
      await expectLater(
        hub.moveGarageDoor(DoorPosition.open, press),
        throwsA(
          isA<HubException>().having(
            (e) => e.message,
            'message',
            'The door is already moving.',
          ),
        ),
      );
      await Future<void>.delayed(const Duration(milliseconds: 300));
      expect(net.copies, hasLength(1));
    });
  });

  test('a read stops waiting on the old network when it changes', () async {
    final net = _Network()..homeUp = false;
    final changes = StreamController<void>();
    final hub = RoutedHub(
      address: _home,
      pin: 'pin',
      settings: await _settings(_withRelay),
      relay: _FakeRelay(),
      hubAt: net.hubAt,
      networkChanges: changes.stream,
    );
    await hub.lights();
    net.silent.add(_relayPort);
    final lights = hub.lights();
    await pumpEventQueue();
    // Twice: the first change isn't home yet.
    changes.add(null);
    await pumpEventQueue();
    net.homeUp = true;
    changes.add(null);
    // Not after the 8 s a silent request gets.
    await lights.timeout(const Duration(seconds: 1));
    expect(net.requests.last, '$_home GET /api/lights');
  });

  test('isUp only asks the home address, even with a relay', () async {
    final net = _Network()..homeUp = false;
    final hub = _routed(net, await _settings(_withRelay), _FakeRelay());
    await pumpEventQueue(); // the route is chosen, and warmed
    net.requests.clear();
    expect(await hub.isUp(), isFalse);
    await pumpEventQueue();
    expect(net.requests, ['$_home GET /api/health']);
  });

  test('choosing the relay sets up its connection at once', () async {
    final net = _Network()..homeUp = false;
    _routed(net, await _settings(_withRelay), _FakeRelay());
    await pumpEventQueue();
    expect(net.requests, [
      '$_home GET /api/health',
      '$_relayPort GET /api/health',
    ]);
  });

  test('choosing home asks nothing more of the relay', () async {
    final net = _Network();
    final relay = _FakeRelay();
    _routed(net, await _settings(_withRelay), relay);
    await pumpEventQueue();
    expect(relay.asked, isEmpty);
    expect(net.requests.where((r) => r.startsWith(_relayPort)), isEmpty);
  });

  test('a network change chooses the route again at once', () async {
    final net = _Network()..homeUp = false;
    final changes = StreamController<void>();
    final hub = RoutedHub(
      address: _home,
      pin: 'pin',
      settings: await _settings(_withRelay),
      relay: _FakeRelay(),
      hubAt: net.hubAt,
      networkChanges: changes.stream,
    );
    await hub.lights();
    expect(hub.viaRelay, isTrue);

    // Home on Wi-Fi again: well within the 30 s a route holds.
    net.homeUp = true;
    changes.add(null);
    await pumpEventQueue();
    expect(hub.viaRelay, isFalse);
    net.requests.clear();
    await hub.lights();
    expect(net.requests, ['$_home GET /api/lights']);
  });

  test('after a network change, it keeps trying while the new network '
      'settles', () async {
    final net = _Network();
    final relay = _FakeRelay();
    final changes = StreamController<void>();
    final hub = RoutedHub(
      address: _home,
      pin: 'pin',
      settings: await _settings(_withRelay),
      relay: relay,
      hubAt: net.hubAt,
      networkChanges: changes.stream,
      retryAfterChange: const Duration(milliseconds: 20),
    );
    await pumpEventQueue();
    expect(hub.viaRelay, isFalse);

    // PIA comes up: home is out of reach, and so is AWS until its DNS works.
    net.homeUp = false;
    relay.up = false;
    changes.add(null);
    await pumpEventQueue();
    expect(relay.asked, hasLength(1));

    relay.up = true;
    await Future<void>.delayed(const Duration(milliseconds: 100));
    // Found without a request from the screens.
    expect(relay.asked, hasLength(2));
    expect(hub.viaRelay, isTrue);
  });

  test('it stops trying after a few goes', () async {
    final net = _Network();
    final relay = _FakeRelay();
    final changes = StreamController<void>();
    RoutedHub(
      address: _home,
      pin: 'pin',
      settings: await _settings(_withRelay),
      relay: relay,
      hubAt: net.hubAt,
      networkChanges: changes.stream,
      retryAfterChange: const Duration(milliseconds: 10),
    );
    await pumpEventQueue();
    net.homeUp = false;
    relay.up = false;
    changes.add(null);
    await Future<void>.delayed(const Duration(milliseconds: 200));
    // The choice at the change, then three more.
    expect(relay.asked, hasLength(1 + RoutedHub.retriesAfterChange));
  });

  test('a choice made before the network changed is not kept', () async {
    final net = _Network()..homeUp = false;
    final relay = _SlowRelay();
    final changes = StreamController<void>();
    final hub = RoutedHub(
      address: _home,
      pin: 'pin',
      settings: await _settings(_withRelay),
      relay: relay,
      hubAt: net.hubAt,
      networkChanges: changes.stream,
    );
    // The first choice is waiting on the relay when the phone gets home.
    await pumpEventQueue();
    net.homeUp = true;
    changes.add(null);
    await pumpEventQueue();
    relay.answer.complete(_relayPort);
    await pumpEventQueue();
    expect(hub.viaRelay, isFalse);
    await hub.lights();
    expect(net.requests.last, '$_home GET /api/lights');
  });

  test('the route is chosen once at the start, and shared', () async {
    final net = _Network()..homeUp = false;
    final relay = _FakeRelay();
    final hub = _routed(net, await _settings(_withRelay), relay);
    // Asked while the first choice is still being made.
    await Future.wait([hub.lights(), hub.garageDoor()]);
    expect(relay.asked, hasLength(1));
    expect(
      net.requests.where((r) => r == '$_home GET /api/health'),
      hasLength(1),
    );
  });

  test('pairing another hub forgets the old one\'s relay', () async {
    final settings = await _settings(_withRelay);
    expect(settings.relay, isNotNull);
    settings.setPairedHub(name: 'hub', address: _home, pin: 'pin');
    expect(settings.relay, isNotNull);
    settings.setPairedHub(name: 'other', address: _home, pin: 'other-pin');
    expect(settings.relay, isNull);
  });

  test('the hub tells its relay', () async {
    final net = _Network();
    final info = await net.hubAt(_home).hubInfo();
    expect(info.id, '0123456789abcdef');
    expect(info.relay, 'example-ats.iot.ap-southeast-2.amazonaws.com');
  });
}
