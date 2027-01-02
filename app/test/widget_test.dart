import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:home_command/hub/hub.dart';
import 'package:home_command/hub/hub_finder.dart';
import 'package:home_command/home/launch_shortcuts.dart';
import 'package:home_command/home/loading_house.dart';
import 'package:home_command/main.dart';
import 'package:home_command/settings/app_settings.dart';
import 'package:home_command/video/stream_player.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Stands in for the hub: [cameras] is what it lists, or [down] makes it
/// unreachable.
class _FakeHub implements Hub {
  _FakeHub(this.address);

  final String address;
  List<Camera> cameraList = const [
    Camera(name: 'front', live: true),
    Camera(name: 'garage', live: true),
    Camera(name: 'alfresco', live: false),
  ];
  bool down = false;

  @override
  Future<bool> isUp() async => !down;

  /// The CA fingerprint it was last asked for with.
  String? pin;

  /// Codes it was paired with.
  final pairCodes = <String>[];

  /// If set, pairing fails with this (like the hub's 403).
  String? pairError;

  @override
  Future<void> pair(String code) async {
    if (down) {
      throw HubUnreachableException("Can't reach the hub at $address.");
    }
    pairCodes.add(code);
    if (pairError case final error?) throw HubException(error);
  }

  @override
  Future<List<Camera>> cameras() async {
    if (down) {
      throw HubUnreachableException("Can't reach the hub at $address.");
    }
    return cameraList;
  }

  @override
  Future<SessionDescription> answer(String camera, SessionDescription offer) =>
      throw UnimplementedError('the fake player never asks');

  /// The vacuum as the hub reports it.
  Vacuum robot = const Vacuum(
    name: 'vacuum',
    online: true,
    state: 'docked',
    battery: 100,
  );

  @override
  Future<Vacuum> vacuum() async {
    if (down) {
      throw HubUnreachableException("Can't reach the hub at $address.");
    }
    return robot;
  }

  /// The door as the hub reports it.
  GarageDoor door = const GarageDoor(
    name: 'garage_door',
    position: DoorPosition.closed,
    online: true,
  );

  /// Where each move asked the door to go.
  final moves = <DoorPosition>[];

  /// Completes the move in progress; until then it's still moving.
  Completer<void>? moving;

  /// If set, the move fails with this (like the hub's 504).
  String? moveError;

  @override
  Future<GarageDoor> garageDoor() async {
    if (down) {
      throw HubUnreachableException("Can't reach the hub at $address.");
    }
    return door;
  }

  /// The latest press, and what completes it when the hub knows presses.
  Press? press;
  Completer<GarageDoor>? reply;

  @override
  Future<GarageDoor> moveGarageDoor(DoorPosition to, Press press) async {
    moves.add(to);
    this.press = press;
    if (door.knowsPresses) return (reply = Completer()).future;
    moving = Completer();
    await moving!.future;
    if (moveError case final error?) throw HubException(error);
    door = GarageDoor(
      name: door.name,
      position: to,
      online: true,
      camera: door.camera,
    );
    return door;
  }

  /// The lights as the hub reports them.
  List<Light> lightList = const [
    Light(name: 'driveway_lights', on: false, online: true),
  ];

  /// Each switch asked for: (name, on).
  final switches = <(String, bool)>[];

  /// If set, switching fails with this (like the hub's 502).
  String? switchError;

  @override
  Future<List<Light>> lights() async {
    if (down) {
      throw HubUnreachableException("Can't reach the hub at $address.");
    }
    return lightList;
  }

  @override
  Future<Light> switchLight(String name, {required bool on}) async {
    switches.add((name, on));
    if (switchError case final error?) throw HubException(error);
    final camera = lightList.where((l) => l.name == name).firstOrNull?.camera;
    final light = Light(name: name, on: on, online: true, camera: camera);
    lightList = [for (final l in lightList) l.name == name ? light : l];
    return light;
  }
}

/// Stands in for WebRTC: the test sets [state] directly.
class _FakePlayer extends StreamPlayer {
  _FakePlayer(this.camera);

  final String camera;
  int starts = 0;
  int stops = 0;
  bool disposed = false;
  StreamState _state = StreamState.connecting;
  String? _error;

  void set(StreamState state, [String? error]) {
    _state = state;
    _error = error;
    notifyListeners();
  }

  @override
  StreamState get state => _state;

  @override
  String? get error => _error;

  @override
  Future<void> start() async {
    starts++;
    set(StreamState.connecting);
  }

  @override
  void stop() {
    stops++;
    set(StreamState.connecting);
  }

  @override
  Widget buildView() =>
      const ColoredBox(key: ValueKey('fake-video'), color: Colors.green);

  @override
  void dispose() {
    disposed = true;
    super.dispose();
  }
}

/// Stands in for mDNS: the test says what's on the network with [see].
class _FakeFinder implements HubFinder {
  final _found = StreamController<List<FoundHub>>.broadcast();
  int searches = 0;

  void see(List<FoundHub> hubs) => _found.add(hubs);

  @override
  Stream<List<FoundHub>> find() {
    searches++;
    return _found.stream;
  }
}

late Map<String, _FakeHub> _hubs;
late List<_FakePlayer> _players;
late _FakeFinder _finder;
late LaunchShortcuts _shortcuts;

/// The fake hub at [address], to set up or inspect.
_FakeHub _hub(String address) =>
    _hubs.putIfAbsent(address, () => _FakeHub(address));

_FakeHub _hubAt(String address, String pin) => _hub(address)..pin = pin;

/// The hub CA fingerprint the app pairs with in these tests.
const _pin = 'Q0EtZmluZ2VycHJpbnQ';

/// What the next scan reads; null as if cancelled.
String? _scanned;

/// The vacuum IDs the Roborock app was opened with, and whether it's there
/// to open.
late List<String?> _roborockOpens;
late bool _roborockInstalled;

Future<bool> _openRoborock(String? duid) async {
  _roborockOpens.add(duid);
  return _roborockInstalled;
}

Future<AppSettings> _pumpApp(
  WidgetTester tester, {
  Map<String, Object> saved = const {},
  String? startLink,
  HomeShortcut? startedFrom,
  // Otherwise left loading, with no camera connected.
  bool connected = true,
}) async {
  tester.view.physicalSize = const Size(1080, 2220);
  tester.view.devicePixelRatio = 2.75;
  addTearDown(tester.view.reset);
  _hubs = {};
  _players = [];
  _finder = _FakeFinder();
  _scanned = null;
  _roborockOpens = [];
  _roborockInstalled = true;
  _shortcuts = LaunchShortcuts();
  addTearDown(_shortcuts.dispose);
  if (startedFrom != null) _shortcuts.open(startedFrom);
  SharedPreferences.setMockInitialValues(saved);
  final settings = await AppSettings.open();
  addTearDown(settings.dispose);
  await tester.pumpWidget(
    MyApp(
      settings: settings,
      hubAt: _hubAt,
      finder: _finder,
      scan: (_) async => _scanned,
      shortcuts: _shortcuts,
      openRoborock: _openRoborock,
      startLink: startLink,
      playerFor: (hub, camera) {
        final player = _FakePlayer(camera);
        _players.add(player);
        return player;
      },
    ),
  );
  await tester.pumpAndSettle();
  if (connected) await _allPlaying(tester);
  return settings;
}

/// The fake player for [camera].
_FakePlayer _player(String camera) =>
    _players.singleWhere((p) => p.camera == camera);

Finder _camera(String name) => find.byKey(ValueKey(('camera', name)));

Finder _homeTile(String name) => find.byKey(ValueKey(('home', name)));

/// From Home, into the Cameras grid, with every camera's video playing (a
/// connecting spinner never lets pumpAndSettle finish).
Future<void> _openCameras(WidgetTester tester) async {
  await tester.tap(_homeTile('cameras'));
  await _openTransition(tester);
  await _allPlaying(tester);
}

/// Every player so far is playing, and the screen has caught up.
Future<void> _allPlaying(WidgetTester tester) async {
  for (final player in _players.where((p) => !p.disposed)) {
    player.set(StreamState.playing);
  }
  await tester.pumpAndSettle();
}

/// "Paired with …" shows with the hub not yet saved, then Home, once its
/// cameras connect.
Future<void> _paired(WidgetTester tester) async {
  expect(find.byKey(const ValueKey('paired')), findsOneWidget);
  expect(find.textContaining('Paired with '), findsOneWidget);
  expect(find.text('Home'), findsNothing);
  await tester.pump(const Duration(seconds: 2));
  await tester.pumpAndSettle();
  await _allPlaying(tester);
}

/// Lets a page push finish. Not pumpAndSettle: the connecting spinner never
/// settles.
Future<void> _openTransition(WidgetTester tester) async {
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 500));
}

void main() {
  group('first run', () {
    /// A pairing link as `hub pair` prints it.
    String link({String code = 'c0de', List<String> addr = const []}) => [
      'homecommand://pair?hub=PI&ca=$_pin&code=$code',
      for (final a in addr) 'addr=${Uri.encodeQueryComponent(a)}',
    ].join('&');

    testWidgets('asks to pair, then goes Home; Cameras lists them', (
      tester,
    ) async {
      final settings = await _pumpApp(tester);
      // Nothing to type until paired.
      expect(find.text('Hub address'), findsNothing);
      _scanned = link(addr: ['192.168.1.50:8443']);
      await tester.tap(find.text('Scan pairing code'));
      await tester.pumpAndSettle();
      await _paired(tester);

      expect(_hub('192.168.1.50:8443').pairCodes, ['c0de']);
      expect(find.text('Paired with PI'), findsNothing);
      expect(_hub('192.168.1.50:8443').pin, _pin);
      expect(settings.hubAddress, '192.168.1.50:8443');
      expect(settings.hubPin, _pin);
      expect(find.text('Home'), findsOneWidget);
      await _openCameras(tester);
      expect(
        find.descendant(
          of: find.byType(AppBar),
          matching: find.text('Cameras'),
        ),
        findsOneWidget,
      );
      expect(find.text('Front'), findsOneWidget);
      expect(find.text('Garage'), findsOneWidget);
      // Not live: shown, but with no video.
      expect(find.text('Alfresco'), findsOneWidget);
      expect(_players.map((p) => p.camera), ['front', 'garage']);
    });

    testWidgets('the hub refusing the code says why, and nothing is saved', (
      tester,
    ) async {
      final settings = await _pumpApp(tester);
      _hub('192.168.1.50:8443').pairError =
          'The pairing code has expired. Make a new one.';
      _scanned = link(addr: ['192.168.1.50:8443']);
      await tester.tap(find.text('Scan pairing code'));
      await tester.pumpAndSettle();

      expect(
        find.text('The pairing code has expired. Make a new one.'),
        findsOne,
      );
      expect(settings.hasHub, isFalse);
      expect(find.text('Home'), findsNothing);
    });

    testWidgets('an unreachable hub says so', (tester) async {
      final settings = await _pumpApp(tester);
      _hub('192.168.1.50:8443').down = true;
      _scanned = link(addr: ['192.168.1.50:8443']);
      await tester.tap(find.text('Scan pairing code'));
      await tester.pumpAndSettle();

      expect(
        find.text("Can't reach PI. Is this phone on the same Wi-Fi?"),
        findsOne,
      );
      expect(settings.hasHub, isFalse);
    });

    testWidgets('a QR code that isn\'t for pairing says so', (tester) async {
      await _pumpApp(tester);
      _scanned = 'https://example.com/';
      await tester.tap(find.text('Scan pairing code'));
      await tester.pumpAndSettle();
      expect(find.text("That isn't a pairing code."), findsOne);
    });

    testWidgets('the hub found on the network with the same CA is used when '
        'the code\'s addresses don\'t answer', (tester) async {
      final settings = await _pumpApp(tester);
      _hub('172.20.0.1:8443').down = true;
      _finder.see(const [
        FoundHub(name: 'OTHER', addresses: ['192.168.1.60:8443'], ca: 'nope'),
        FoundHub(name: 'PI', addresses: ['192.168.1.50:8443'], ca: _pin),
      ]);
      await tester.pumpAndSettle();
      _scanned = link(addr: ['172.20.0.1:8443']);
      await tester.tap(find.text('Scan pairing code'));
      await tester.pumpAndSettle();
      await _paired(tester);

      expect(settings.hubAddress, '192.168.1.50:8443');
      expect(_hub('192.168.1.60:8443').pairCodes, isEmpty);
    });

    testWidgets('a start link pairs straight away', (tester) async {
      final settings = await _pumpApp(
        tester,
        startLink: link(addr: ['10.0.2.2:8443']),
      );
      await _paired(tester);
      expect(_hub('10.0.2.2:8443').pairCodes, ['c0de']);
      expect(settings.hubAddress, '10.0.2.2:8443');
      expect(find.text('Home'), findsOneWidget);
    });

    testWidgets('a hub saved before pairing existed asks to pair', (
      tester,
    ) async {
      await _pumpApp(tester, saved: {'hubAddress': '192.168.1.10:8080'});
      expect(find.text('Scan pairing code'), findsOneWidget);
      expect(find.text('Home'), findsNothing);
    });
  });

  group('home', () {
    const saved = {'hubAddress': '192.168.1.10:8080', 'hubPin': _pin};

    testWidgets(
      'has Cameras and Garage door side by side, then Lights and Vacuum',
      (tester) async {
        await _pumpApp(tester, saved: saved);
        expect(find.text('Home'), findsOneWidget);
        for (final tile in ['cameras', 'garage-door', 'lights', 'vacuum']) {
          expect(_homeTile(tile), findsOneWidget);
        }
        // Side by side, Cameras first.
        expect(
          tester.getCenter(_homeTile('cameras')).dx,
          lessThan(tester.getCenter(_homeTile('garage-door')).dx),
        );

        InkWell inkIn(String tile) => tester.widget<InkWell>(
          find.descendant(of: _homeTile(tile), matching: find.byType(InkWell)),
        );
        expect(inkIn('cameras').onTap, isNotNull);
        expect(inkIn('garage-door').onTap, isNotNull);
        expect(inkIn('lights').onTap, isNotNull);
        expect(inkIn('vacuum').onTap, isNotNull);
        // Lights starts the next row, under Cameras.
        expect(
          tester.getCenter(_homeTile('lights')).dx,
          tester.getCenter(_homeTile('cameras')).dx,
        );
        expect(
          tester.getCenter(_homeTile('lights')).dy,
          greaterThan(tester.getCenter(_homeTile('cameras')).dy),
        );
        // Vacuum is beside it.
        expect(
          tester.getCenter(_homeTile('vacuum')),
          Offset(
            tester.getCenter(_homeTile('garage-door')).dx,
            tester.getCenter(_homeTile('lights')).dy,
          ),
        );
      },
    );
  });

  group('vacuum', () {
    const saved = {'hubAddress': '192.168.1.10:8080', 'hubPin': _pin};
    String state(WidgetTester tester) => tester
        .widget<Text>(find.byKey(const ValueKey(('vacuum', 'state'))))
        .data!;

    /// From Home into Vacuum, with the hub reporting [as].
    Future<_FakeHub> openVacuum(
      WidgetTester tester, {
      Vacuum? as,
      bool down = false,
    }) async {
      await _pumpApp(tester, saved: saved);
      final hub = _hub('192.168.1.10:8080')..down = down;
      if (as != null) hub.robot = as;
      await tester.tap(_homeTile('vacuum'));
      await tester.pump();
      await tester.pump(const Duration(seconds: 1));
      return hub;
    }

    /// Stops the polling, which would outlive the test.
    Future<void> leave(WidgetTester tester) async {
      await tester.pageBack();
      await tester.pumpAndSettle();
    }

    testWidgets('docked: the state and the battery, nothing else', (
      tester,
    ) async {
      await openVacuum(tester);
      expect(state(tester), 'Docked');
      expect(find.text('Battery 100%'), findsOneWidget);
      expect(find.textContaining('m²'), findsNothing);
      expect(find.textContaining('rror'), findsNothing);
      await leave(tester);
    });

    testWidgets('cleaning: how far, the area and the time, kept up to date', (
      tester,
    ) async {
      final hub = await openVacuum(
        tester,
        as: const Vacuum(
          name: 'vacuum',
          online: true,
          state: 'cleaning',
          battery: 87,
          progress: 44,
          cleanAreaM2: 26,
          cleanSeconds: 1620,
        ),
      );
      expect(state(tester), 'Cleaning · 44%');
      expect(find.text('Battery 87%'), findsOneWidget);
      expect(find.text('26 m² · 27 min'), findsOneWidget);

      hub.robot = const Vacuum(
        name: 'vacuum',
        online: true,
        state: 'emptying_bin',
        battery: 60,
      );
      await tester.pump(const Duration(seconds: 3));
      await tester.pump();
      expect(state(tester), 'Emptying bin');
      expect(find.textContaining('m²'), findsNothing);
      await leave(tester);
    });

    testWidgets('errors show their numbers', (tester) async {
      await openVacuum(
        tester,
        as: const Vacuum(
          name: 'vacuum',
          online: true,
          state: 'state_77',
          battery: 50,
          error: 5,
          dockError: 38,
        ),
      );
      expect(state(tester), 'State 77');
      expect(find.text('Error 5'), findsOneWidget);
      expect(find.text('Dock error 38'), findsOneWidget);
      await leave(tester);
    });

    testWidgets('one the hub can\'t reach is not responding', (tester) async {
      await openVacuum(
        tester,
        as: const Vacuum(
          name: 'vacuum',
          online: false,
          state: 'cleaning',
          battery: 87,
          progress: 44,
          cleanAreaM2: 26,
          cleanSeconds: 1620,
        ),
      );
      expect(state(tester), 'Not responding');
      expect(find.textContaining('Battery'), findsNothing);
      expect(find.textContaining('m²'), findsNothing);
      await leave(tester);
    });

    testWidgets('losing the hub keeps the last state, under the error', (
      tester,
    ) async {
      final hub = await openVacuum(tester);
      hub.down = true;
      await tester.pump(const Duration(seconds: 3));
      await tester.pump();
      expect(find.byKey(const ValueKey(('vacuum', 'error'))), findsOneWidget);
      expect(state(tester), 'Docked');
      await leave(tester);
    });

    testWidgets('opens the Roborock app on this vacuum', (tester) async {
      const robot = Vacuum(name: 'vacuum', online: true, duid: 'abc123');
      await openVacuum(tester, as: robot);
      await tester.tap(find.text('Open Roborock'));
      expect(_roborockOpens, ['abc123']);
      await leave(tester);
    });

    testWidgets('opens the Roborock app, even with no hub', (tester) async {
      await openVacuum(tester, down: true);
      await tester.tap(find.text('Open Roborock'));
      await tester.pump();
      expect(_roborockOpens, [null]);
      expect(find.byType(SnackBar), findsNothing);

      _roborockInstalled = false;
      await tester.tap(find.text('Open Roborock'));
      await tester.pump();
      expect(find.text('Roborock not installed'), findsOneWidget);
      await leave(tester);
    });

    testWidgets('no hub at first: the error, and Retry', (tester) async {
      final hub = await openVacuum(tester, down: true);
      expect(find.textContaining("Can't reach the hub"), findsOneWidget);
      hub.down = false;
      await tester.tap(find.text('Retry'));
      await tester.pump();
      await tester.pump();
      expect(state(tester), 'Docked');
      await leave(tester);
    });
  });

  group('lights', () {
    const saved = {'hubAddress': '192.168.1.10:8080', 'hubPin': _pin};
    Finder light(String name) => find.byKey(ValueKey(('light', name)));
    SwitchListTile tile(WidgetTester tester, String name) =>
        tester.widget<SwitchListTile>(light(name));

    /// From Home into Lights, with the hub reporting [as].
    Future<_FakeHub> openLights(WidgetTester tester, {List<Light>? as}) async {
      await _pumpApp(tester, saved: saved);
      final hub = _hub('192.168.1.10:8080');
      if (as != null) hub.lightList = as;
      await tester.tap(_homeTile('lights'));
      await tester.pumpAndSettle();
      return hub;
    }

    /// Leaves the screen so its poll timer stops.
    Future<void> leave(WidgetTester tester) async {
      await tester.pageBack();
      await tester.pumpAndSettle();
    }

    testWidgets('each light is a switch named after it', (tester) async {
      await openLights(tester);
      expect(
        find.descendant(of: find.byType(AppBar), matching: find.text('Lights')),
        findsOneWidget,
      );
      expect(find.text('Driveway lights'), findsOneWidget);
      expect(tile(tester, 'driveway_lights').value, isFalse);
      expect(tile(tester, 'driveway_lights').onChanged, isNotNull);
      expect(find.text('Not responding'), findsNothing);
      // No camera linked: no video.
      expect(find.byKey(const ValueKey(('lights', 'camera'))), findsNothing);
      await leave(tester);
    });

    testWidgets('the lights\' camera plays above them, already connected', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      _hub('192.168.1.10:8080').lightList = const [
        Light(
          name: 'driveway_lights',
          on: false,
          online: true,
          camera: 'front',
        ),
      ];
      await tester.tap(_homeTile('lights'));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('fake-video')), findsOneWidget);
      final video = find.byKey(const ValueKey(('lights', 'camera')));
      expect(video, findsOneWidget);
      // Video on top, then the switches.
      expect(
        tester.getRect(video).bottom,
        lessThanOrEqualTo(tester.getRect(light('driveway_lights')).top),
      );

      // Switching keeps the same video playing.
      await tester.tap(light('driveway_lights'));
      await tester.pump();
      await tester.pump();
      expect(tile(tester, 'driveway_lights').value, isTrue);
      expect(find.byKey(const ValueKey('fake-video')), findsOneWidget);

      await leave(tester);
      expect(_players, hasLength(2));
      expect(_player('front').starts, 1);
      expect(_player('front').disposed, isFalse);
    });

    testWidgets('switching one on asks the hub and shows it on', (
      tester,
    ) async {
      final hub = await openLights(tester);
      await tester.tap(light('driveway_lights'));
      await tester.pumpAndSettle();
      expect(hub.switches, [('driveway_lights', true)]);
      expect(tile(tester, 'driveway_lights').value, isTrue);
      await leave(tester);
    });

    testWidgets('a switch that fails says why and shows it as it was', (
      tester,
    ) async {
      final hub = await openLights(tester);
      hub.switchError = 'driveway_lights: could not reach the plug';
      await tester.tap(light('driveway_lights'));
      await tester.pumpAndSettle();
      expect(
        find.descendant(
          of: find.byType(SnackBar),
          matching: find.text('driveway_lights: could not reach the plug'),
        ),
        findsOneWidget,
      );
      expect(tile(tester, 'driveway_lights').value, isFalse);
      await leave(tester);
    });

    testWidgets('a light changed elsewhere shows up without a tap', (
      tester,
    ) async {
      final hub = await openLights(tester);
      // The plug's own schedule switched it on.
      hub.lightList = const [
        Light(name: 'driveway_lights', on: true, online: true),
      ];
      await tester.pump(const Duration(seconds: 3));
      await tester.pumpAndSettle();
      expect(tile(tester, 'driveway_lights').value, isTrue);
      await leave(tester);
    });

    testWidgets('a plug the hub can\'t reach can\'t be switched', (
      tester,
    ) async {
      await openLights(
        tester,
        as: const [Light(name: 'driveway_lights', on: null, online: false)],
      );
      expect(find.text('Not responding'), findsOneWidget);
      expect(tile(tester, 'driveway_lights').onChanged, isNull);
      await leave(tester);
    });

    testWidgets('a hub that is down says so, and Retry tries again', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      final hub = _hub('192.168.1.10:8080')..down = true;
      await tester.tap(_homeTile('lights'));
      await tester.pumpAndSettle();
      expect(find.text("Can't reach the hub at 192.168.1.10:8080."), findsOne);
      hub.down = false;
      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();
      expect(find.text('Driveway lights'), findsOneWidget);
      await leave(tester);
    });
  });

  group('garage door', () {
    const saved = {'hubAddress': '192.168.1.10:8080', 'hubPin': _pin};
    Finder part(String name) => find.byKey(ValueKey(('garage-door', name)));
    Finder video(String camera) =>
        find.byKey(ValueKey(('garage-door', 'camera', camera)));
    String stateText(WidgetTester tester) =>
        tester.widget<Text>(part('state')).data!;
    String buttonText(WidgetTester tester) => tester
        .widgetList<Text>(
          find.descendant(of: part('move'), matching: find.byType(Text)),
        )
        .single
        .data!;
    bool buttonEnabled(WidgetTester tester) =>
        tester.widget<FilledButton>(part('move')).onPressed != null;

    GarageDoor door(DoorPosition position, {bool online = true}) =>
        GarageDoor(name: 'garage_door', position: position, online: online);

    /// From Home into the Garage door screen, with the hub reporting [as].
    Future<_FakeHub> openDoor(WidgetTester tester, {GarageDoor? as}) async {
      await _pumpApp(tester, saved: saved);
      final hub = _hub('192.168.1.10:8080');
      if (as != null) hub.door = as;
      await tester.tap(_homeTile('garage-door'));
      await tester.pumpAndSettle();
      return hub;
    }

    /// Leaves the screen so its poll timer stops.
    Future<void> leave(WidgetTester tester) async {
      await tester.pageBack();
      await tester.pumpAndSettle();
    }

    testWidgets('its launcher shortcut opens it, and never moves the door', (
      tester,
    ) async {
      await _pumpApp(
        tester,
        saved: saved,
        startedFrom: HomeShortcut.garageDoor,
      );
      final hub = _hub('192.168.1.10:8080');
      expect(stateText(tester), 'Closed');
      expect(buttonText(tester), 'Open');
      expect(hub.moves, isEmpty);
      // Back goes Home, as from its tile.
      await leave(tester);
      expect(find.text('Home'), findsOneWidget);
    });

    testWidgets('its shortcut, tapped on another screen, opens it from Home', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      final hub = _hub('192.168.1.10:8080');
      await tester.tap(_homeTile('lights'));
      await tester.pumpAndSettle();
      _shortcuts.open(HomeShortcut.garageDoor);
      await tester.pumpAndSettle();
      expect(stateText(tester), 'Closed');
      expect(hub.moves, isEmpty);
      await leave(tester);
      expect(find.text('Home'), findsOneWidget);
    });

    testWidgets('shows Closed with an Open button', (tester) async {
      await openDoor(tester);
      expect(find.text('Garage door'), findsWidgets);
      expect(stateText(tester), 'Closed');
      expect(buttonText(tester), 'Open');
      expect(buttonEnabled(tester), isTrue);
      // No camera linked: no video.
      expect(find.byKey(const ValueKey('fake-video')), findsNothing);
      await leave(tester);
    });

    testWidgets('the door\'s camera plays above it, already connected', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      _hub('192.168.1.10:8080').door = const GarageDoor(
        name: 'garage_door',
        position: DoorPosition.closed,
        online: true,
        camera: 'garage',
      );
      await tester.tap(_homeTile('garage-door'));
      await tester.pumpAndSettle();
      expect(video('garage'), findsOneWidget);
      expect(find.byKey(const ValueKey('fake-video')), findsOneWidget);
      // Video on top, then the state and the button.
      expect(
        tester.getRect(video('garage')).bottom,
        lessThanOrEqualTo(tester.getRect(part('state')).top),
      );
      expect(stateText(tester), 'Closed');
      expect(buttonText(tester), 'Open');

      await leave(tester);
      expect(_players, hasLength(2));
      expect(_player('garage').starts, 1);
      expect(_player('garage').disposed, isFalse);
    });

    testWidgets('more cameras play above the door\'s, with the button still '
        'on screen', (tester) async {
      tester.view.physicalSize = const Size(1080, 2220);
      tester.view.devicePixelRatio = 2.75;
      addTearDown(tester.view.reset);
      await _pumpApp(tester, saved: saved);
      final hub = _hub('192.168.1.10:8080');
      hub.door = const GarageDoor(
        name: 'garage_door',
        position: DoorPosition.closed,
        online: true,
        camera: 'garage',
        moreCameras: ['front'],
        sensor: DoorPosition.closed,
        seenByCamera: DoorPosition.closed,
      );
      await tester.tap(_homeTile('garage-door'));
      await _openTransition(tester);
      expect(_players.map((p) => p.camera), ['front', 'garage']);
      expect(_players.map((p) => p.starts), [1, 1]);

      // With the line below the button too.
      hub.down = true;
      await tester.pump(const Duration(seconds: 3));
      await tester.pump();
      final garage = tester.getRect(video('garage'));
      final front = tester.getRect(video('front'));
      expect(garage.size, front.size);
      expect(garage.width / garage.height, closeTo(352 / 288, 0.01));
      expect(front.bottom, lessThan(garage.top));
      expect(garage.bottom, lessThan(tester.getRect(part('state')).top));
      expect(
        tester.getRect(part('reconnecting')).bottom,
        lessThan(2220 / 2.75),
      );

      await leave(tester);
    });

    testWidgets('closing asks first, then shows Closing… until it\'s done', (
      tester,
    ) async {
      final hub = await openDoor(tester, as: door(DoorPosition.open));
      expect(stateText(tester), 'Open');

      await tester.tap(part('move'));
      await tester.pumpAndSettle();
      expect(find.text('Close the garage door?'), findsOneWidget);
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(hub.moves, isEmpty);

      await tester.tap(part('move'));
      await tester.pumpAndSettle();
      await tester.tap(part('confirm'));
      await tester.pump();
      expect(hub.moves, [DoorPosition.closed]);
      expect(buttonText(tester), 'Closing…');
      expect(buttonEnabled(tester), isFalse);

      hub.moving!.complete();
      await tester.pump();
      expect(stateText(tester), 'Closed');
      expect(buttonText(tester), 'Open');
      await leave(tester);
    });

    testWidgets('the camera and the sensor each show their reading', (
      tester,
    ) async {
      String? readings() =>
          tester.widgetList<Text>(part('readings')).singleOrNull?.data;
      await openDoor(
        tester,
        as: const GarageDoor(
          name: 'garage_door',
          position: DoorPosition.open,
          online: true,
          sensor: DoorPosition.open,
          seenByCamera: DoorPosition.open,
        ),
      );
      expect(readings(), 'Camera: open · Sensor: open');
      // Just below the state, above the button.
      expect(
        tester.getRect(part('readings')).top,
        greaterThan(tester.getRect(part('state')).bottom),
      );
      expect(
        tester.getRect(part('readings')).bottom,
        lessThan(tester.getRect(part('move')).top),
      );

      _hub('192.168.1.10:8080').door = const GarageDoor(
        name: 'garage_door',
        position: DoorPosition.closed,
        online: false,
        sensor: DoorPosition.unknown,
        seenByCamera: DoorPosition.unknown,
      );
      await tester.pump(const Duration(seconds: 3));
      expect(readings(), 'Camera: no picture · Sensor: not responding');

      // No camera watching the door: no line.
      _hub('192.168.1.10:8080').door = door(DoorPosition.closed);
      await tester.pump(const Duration(seconds: 3));
      expect(readings(), isNull);
      await leave(tester);
    });

    testWidgets('the state says how far open the door is, partway only', (
      tester,
    ) async {
      GarageDoor seen(DoorPosition position, int? percent) => GarageDoor(
        name: 'garage_door',
        position: position,
        online: true,
        sensor: DoorPosition.closed,
        seenByCamera: position,
        openPercent: percent,
      );
      // Stopped partway.
      final hub = await openDoor(tester, as: seen(DoorPosition.open, 60));
      expect(stateText(tester), 'Open · 60%');

      hub.door = seen(DoorPosition.opening, 45);
      await tester.pump(const Duration(seconds: 3));
      expect(stateText(tester), 'Opening · 45%');

      // At the ends the state says it all.
      hub.door = seen(DoorPosition.open, 100);
      await tester.pump(const Duration(seconds: 3));
      expect(stateText(tester), 'Open');
      hub.door = seen(DoorPosition.closed, 0);
      await tester.pump(const Duration(seconds: 3));
      expect(stateText(tester), 'Closed');

      // No percentage (the sensor's state, or an older hub).
      hub.door = seen(DoorPosition.open, null);
      await tester.pump(const Duration(seconds: 3));
      expect(stateText(tester), 'Open');
      await leave(tester);
    });

    testWidgets('a move the camera sees shows, and polls quicker till done', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      final hub = _hub('192.168.1.10:8080')..door = door(DoorPosition.closing);
      await tester.tap(_homeTile('garage-door'));
      // Not pumpAndSettle: the button's spinner never settles.
      await _openTransition(tester);
      expect(stateText(tester), 'Closing');
      expect(buttonText(tester), 'Closing…');
      expect(buttonEnabled(tester), isFalse);

      hub.door = door(DoorPosition.closed);
      // Within the quick poll, not the usual 3 s.
      await tester.pump(const Duration(milliseconds: 1100));
      expect(stateText(tester), 'Closed');
      expect(buttonText(tester), 'Open');
      expect(buttonEnabled(tester), isTrue);

      hub.door = door(DoorPosition.opening);
      await tester.pump(const Duration(milliseconds: 1100));
      expect(stateText(tester), 'Closed', reason: 'at rest: the usual 3 s');
      await tester.pump(const Duration(seconds: 2));
      expect(stateText(tester), 'Opening');
      expect(buttonText(tester), 'Opening…');
      await leave(tester);
    });

    testWidgets('a move that fails says why and sends nothing more', (
      tester,
    ) async {
      final hub = await openDoor(tester, as: door(DoorPosition.open));
      hub.moveError = 'The door is still open after 45s.';
      await tester.tap(part('move'));
      await tester.pumpAndSettle();
      await tester.tap(part('confirm'));
      await tester.pump();
      hub.moving!.complete();
      await tester.pump();
      expect(
        tester.widget<Text>(part('error')).data,
        'The door is still open after 45s.',
      );
      expect(hub.moves, [DoorPosition.closed]);
      expect(buttonEnabled(tester), isTrue);
      await leave(tester);
    });

    testWidgets('an opener the hub can\'t reach can\'t be moved', (
      tester,
    ) async {
      await openDoor(tester, as: door(DoorPosition.unknown, online: false));
      expect(stateText(tester), 'Not responding');
      expect(buttonEnabled(tester), isFalse);
      await leave(tester);
    });

    testWidgets('opened with the hub out of reach, it waits 10 s before '
        'saying so', (tester) async {
      await _pumpApp(tester, saved: saved);
      final hub = _hub('192.168.1.10:8080')..down = true;
      await tester.tap(_homeTile('garage-door'));
      await _openTransition(tester);
      await tester.pump(const Duration(seconds: 8));
      expect(find.byType(CircularProgressIndicator), findsOne);
      expect(find.text('No connection'), findsNothing);
      await tester.pump(const Duration(seconds: 2));
      expect(find.text('No connection'), findsOne);

      // Still trying.
      hub.down = false;
      await tester.pump(const Duration(seconds: 1));
      await tester.pump();
      expect(stateText(tester), 'Closed');
      await leave(tester);
    });

    group('with a hub that knows presses', () {
      /// The door, with [press] at [step] if given.
      GarageDoor at(
        DoorPosition position, {
        Press? press,
        MoveStep step = MoveStep.moving,
        String? error,
      }) => GarageDoor(
        name: 'garage_door',
        position: position,
        online: true,
        knowsPresses: true,
        move: press == null
            ? null
            : DoorMove(id: press.id, step: step, error: error),
      );
      String? line(WidgetTester tester, String name) =>
          tester.widgetList<Text>(part(name)).singleOrNull?.data;

      Future<void> pressOpen(WidgetTester tester) async {
        await tester.tap(part('move'));
        await tester.pumpAndSettle();
        await tester.tap(part('confirm'));
        await tester.pump();
        // The dialog goes away.
        await tester.pump(const Duration(milliseconds: 300));
      }

      Future<void> seconds(WidgetTester tester, int count) async {
        for (var i = 0; i < count; i++) {
          await tester.pump(const Duration(seconds: 1));
        }
        await tester.pump();
      }

      testWidgets('a press shows Sending…, Opening…, then where it got', (
        tester,
      ) async {
        final hub = await openDoor(tester, as: at(DoorPosition.closed));
        await pressOpen(tester);
        expect(hub.moves, [DoorPosition.open]);
        expect(buttonText(tester), 'Sending…');
        expect(buttonEnabled(tester), isFalse);

        hub.door = at(DoorPosition.closed, press: hub.press);
        hub.reply!.complete(hub.door);
        await tester.pump();
        expect(buttonText(tester), 'Opening…');
        expect(buttonEnabled(tester), isFalse);

        hub.door = at(DoorPosition.open, press: hub.press, step: MoveStep.done);
        await seconds(tester, 1);
        expect(stateText(tester), 'Open');
        expect(buttonText(tester), 'Close');
        expect(buttonEnabled(tester), isTrue);
        expect(line(tester, 'error'), isNull);
        await leave(tester);
      });

      testWidgets('a move that fails later says why', (tester) async {
        final hub = await openDoor(tester, as: at(DoorPosition.closed));
        await pressOpen(tester);
        hub.door = at(DoorPosition.closed, press: hub.press);
        hub.reply!.complete(hub.door);
        await tester.pump();
        hub.door = at(
          DoorPosition.closed,
          press: hub.press,
          step: MoveStep.failed,
          error: 'The door is still closed after 45s.',
        );
        await seconds(tester, 1);
        expect(line(tester, 'error'), 'The door is still closed after 45s.');
        expect(buttonText(tester), 'Open');
        expect(buttonEnabled(tester), isTrue);
        await leave(tester);
      });

      testWidgets('a lost hub shows Reconnecting…, then No connection', (
        tester,
      ) async {
        final hub = await openDoor(tester, as: at(DoorPosition.closed));
        hub.down = true;
        await seconds(tester, 3);
        expect(stateText(tester), 'Closed');
        expect(line(tester, 'reconnecting'), 'Reconnecting…');
        expect(line(tester, 'error'), isNull);
        // It can still be pressed.
        expect(buttonEnabled(tester), isTrue);

        await seconds(tester, 11);
        expect(line(tester, 'reconnecting'), isNull);
        expect(line(tester, 'error'), 'No connection');
        expect(stateText(tester), 'Closed');

        hub.down = false;
        await seconds(tester, 1);
        expect(line(tester, 'error'), isNull);
        expect(line(tester, 'reconnecting'), isNull);
        await leave(tester);
      });

      testWidgets('a press with no answer that did arrive carries on', (
        tester,
      ) async {
        final hub = await openDoor(tester, as: at(DoorPosition.closed));
        hub.down = true;
        await pressOpen(tester);
        await seconds(tester, 9);
        hub.reply!.completeError(const HubUnreachableException('gone'));
        await tester.pump();
        expect(buttonText(tester), 'Sending…');
        expect(buttonEnabled(tester), isFalse);
        expect(line(tester, 'reconnecting'), 'Reconnecting…');

        hub
          ..down = false
          ..door = at(DoorPosition.opening, press: hub.press);
        await seconds(tester, 1);
        expect(buttonText(tester), 'Opening…');
        expect(line(tester, 'reconnecting'), isNull);
        expect(line(tester, 'error'), isNull);
        expect(hub.moves, hasLength(1));
        await leave(tester);
      });

      testWidgets('a press that never arrived says Not sent, once it '
          'can\'t any more', (tester) async {
        final hub = await openDoor(tester, as: at(DoorPosition.closed));
        await pressOpen(tester);
        await seconds(tester, 10);
        hub.reply!.completeError(const HubUnreachableException('gone'));
        // The hub is back without it, but a copy could still be on its way.
        await seconds(tester, 3);
        expect(line(tester, 'error'), isNull);
        expect(line(tester, 'reconnecting'), 'Reconnecting…');
        expect(buttonEnabled(tester), isFalse);

        await seconds(tester, 4);
        expect(line(tester, 'error'), 'Not sent');
        expect(line(tester, 'reconnecting'), isNull);
        expect(buttonText(tester), 'Open');
        expect(buttonEnabled(tester), isTrue);
        expect(hub.moves, hasLength(1));
        await leave(tester);
      });

      testWidgets('a press the hub refuses says why', (tester) async {
        final hub = await openDoor(tester, as: at(DoorPosition.closed));
        await pressOpen(tester);
        hub.reply!.completeError(
          const HubException('The door is already moving.'),
        );
        await tester.pump();
        expect(line(tester, 'error'), 'The door is already moving.');
        expect(buttonEnabled(tester), isTrue);
        await leave(tester);
      });
    });
  });

  group('with a hub', () {
    const saved = {'hubAddress': '192.168.1.10:8080', 'hubPin': _pin};

    Finder videoIn(String camera) => find.descendant(
      of: _camera(camera),
      matching: find.byKey(const ValueKey('fake-video')),
    );
    Finder title(String text) =>
        find.descendant(of: find.byType(AppBar), matching: find.text(text));

    testWidgets('loads until every camera is connected, then Home', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved, connected: false);
      expect(find.byType(LoadingHouse), findsOneWidget);
      expect(find.text('Home'), findsNothing);
      expect(_players.map((p) => p.camera), ['front', 'garage']);

      _player('front').set(StreamState.playing);
      await tester.pump();
      expect(find.byType(LoadingHouse), findsOneWidget);
      // One that can't connect doesn't hold it up.
      _player('garage').set(StreamState.failed, 'No video from the camera.');
      await tester.pumpAndSettle();
      expect(find.byType(LoadingHouse), findsNothing);
      expect(find.text('Home'), findsOneWidget);
    });

    testWidgets('a slow camera holds up the app for 8 s at most', (
      tester,
    ) async {
      await _pumpApp(
        tester,
        saved: saved,
        connected: false,
        startedFrom: HomeShortcut.garageDoor,
      );
      _player('front').set(StreamState.playing);
      await tester.pump(const Duration(seconds: 7));
      expect(find.byType(LoadingHouse), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
      await _openTransition(tester);
      expect(find.byType(LoadingHouse), findsNothing);
      // On to where it was started for.
      expect(find.byKey(const ValueKey(('garage-door', 'move'))), findsOne);
      await tester.pageBack();
      await tester.pumpAndSettle();
    });

    testWidgets('out of sight for 30 s, the videos stop until it\'s back', (
      tester,
    ) async {
      Future<void> go(List<AppLifecycleState> states) async {
        for (final state in states) {
          tester.binding.handleAppLifecycleStateChanged(state);
        }
        await tester.pump();
      }

      const away = [
        AppLifecycleState.inactive,
        AppLifecycleState.hidden,
        AppLifecycleState.paused,
      ];
      const back = [
        AppLifecycleState.hidden,
        AppLifecycleState.inactive,
        AppLifecycleState.resumed,
      ];
      await _pumpApp(tester, saved: saved);
      await go(away);
      await tester.pump(const Duration(seconds: 29));
      await go(back);
      await tester.pump(const Duration(minutes: 1));
      expect(_players.map((p) => (p.starts, p.stops)), [(1, 0), (1, 0)]);

      await go(away);
      await tester.pump(const Duration(seconds: 30));
      expect(_players.map((p) => (p.starts, p.stops)), [(1, 1), (1, 1)]);
      await go(back);
      expect(_players.map((p) => p.starts), [2, 2]);
      // Home stays: no second loading screen.
      expect(find.text('Home'), findsOneWidget);
    });

    testWidgets('opening Cameras tries a camera that failed again', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      _player('front').set(StreamState.failed, 'Lost the video.');
      await tester.tap(_homeTile('cameras'));
      await _openTransition(tester);
      expect(_player('front').starts, 2);
      expect(_player('garage').starts, 1);
    });

    testWidgets('every live camera plays in the grid; leaving keeps them', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      await tester.tap(_homeTile('cameras'));
      await tester.pumpAndSettle();
      expect(videoIn('front'), findsOneWidget);
      expect(videoIn('garage'), findsOneWidget);
      // No video: a tile with its name, and no player.
      expect(videoIn('alfresco'), findsNothing);
      expect(find.text('Alfresco'), findsOneWidget);
      // Two to a row.
      expect(
        tester.getCenter(_camera('garage')).dy,
        tester.getCenter(_camera('front')).dy,
      );

      await tester.pageBack();
      await tester.pumpAndSettle();
      await _openCameras(tester);
      expect(_players.map((p) => p.camera), ['front', 'garage']);
      expect(_players.map((p) => p.starts), [1, 1]);
      expect(_players.any((p) => p.disposed), isFalse);
    });

    testWidgets('tapping a camera fills the screen with the same video', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      await _openCameras(tester);
      final garage = _players[1];

      await tester.tap(_camera('garage'));
      await tester.pumpAndSettle();
      expect(title('Garage'), findsOneWidget);
      expect(find.byKey(const ValueKey('fake-video')), findsOneWidget);
      // No second connection.
      expect(_players, hasLength(2));
      expect(garage.starts, 1);

      await tester.pageBack();
      await tester.pumpAndSettle();
      expect(title('Cameras'), findsOneWidget);
      expect(garage.disposed, isFalse);
      expect(videoIn('garage'), findsOneWidget);
    });

    testWidgets('a failed camera shows why, and Retry restarts only it', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      await _openCameras(tester);
      final [front, garage] = _players;

      front.set(StreamState.failed, 'Lost the video.');
      await tester.pump();
      expect(find.text('Lost the video.'), findsOneWidget);
      await tester.tap(find.text('Retry'));
      await tester.pump();
      expect(front.starts, 2);
      expect(garage.starts, 1);
      expect(
        find.descendant(
          of: _camera('front'),
          matching: find.byType(CircularProgressIndicator),
        ),
        findsOneWidget,
      );
    });

    testWidgets('a camera without video can\'t be opened', (tester) async {
      await _pumpApp(tester, saved: saved);
      await _openCameras(tester);
      await tester.tap(find.text('Alfresco'));
      await tester.pumpAndSettle();
      expect(title('Cameras'), findsOneWidget);
      expect(_players, hasLength(2));
    });

    testWidgets('a refresh starts a camera that came back', (tester) async {
      await _pumpApp(tester, saved: saved);
      await _openCameras(tester);
      _hub('192.168.1.10:8080').cameraList = const [
        Camera(name: 'front', live: true),
        Camera(name: 'garage', live: true),
        Camera(name: 'alfresco', live: true),
      ];
      await tester.drag(find.text('Front'), const Offset(0, 300));
      await tester.pump();
      await tester.pump(const Duration(seconds: 1));
      await _allPlaying(tester);
      // The others keep going; only Alfresco is new.
      expect(_players.map((p) => p.camera), ['front', 'garage', 'alfresco']);
      expect(_players.map((p) => p.starts), [1, 1, 1]);
      expect(videoIn('alfresco'), findsOneWidget);
    });

    testWidgets('a failed refresh keeps the list and says why', (tester) async {
      await _pumpApp(tester, saved: saved);
      await _openCameras(tester);
      _hub('192.168.1.10:8080').down = true;
      await tester.drag(find.text('Front'), const Offset(0, 300));
      await tester.pumpAndSettle();
      expect(find.text('Front'), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(SnackBar),
          matching: find.text("Can't reach the hub at 192.168.1.10:8080."),
        ),
        findsOneWidget,
      );
    });
    testWidgets('pairing again from Home switches hub; Cameras then lists '
        'the new hub\'s', (tester) async {
      final settings = await _pumpApp(tester, saved: saved);
      _hub('192.168.1.50:8443').cameraList = const [
        Camera(name: 'water_feature', live: true),
      ];
      await tester.tap(find.byIcon(Icons.settings));
      await tester.pumpAndSettle();
      _scanned =
          'homecommand://pair?hub=NEW&ca=bmV3&code=abc&addr=192.168.1.50%3A8443';
      await tester.tap(find.text('Scan pairing code'));
      await tester.pumpAndSettle();
      await _paired(tester);

      expect(_hub('192.168.1.50:8443').pairCodes, ['abc']);
      expect(settings.hubName, 'NEW');
      expect(settings.hubAddress, '192.168.1.50:8443');
      expect(settings.hubPin, 'bmV3');
      expect(find.text('Home'), findsOneWidget);
      await _openCameras(tester);
      expect(find.text('Water feature'), findsOneWidget);
      expect(find.text('Garage'), findsNothing);
    });
  });

  testWidgets('a hub that is down shows the problem in Cameras, and Retry', (
    tester,
  ) async {
    _hubs = {};
    _players = [];
    final address = '192.168.1.10:8080';
    tester.view.physicalSize = const Size(1080, 2220);
    tester.view.devicePixelRatio = 2.75;
    addTearDown(tester.view.reset);
    SharedPreferences.setMockInitialValues({
      'hubAddress': address,
      'hubPin': _pin,
    });
    final settings = await AppSettings.open();
    _hub(address).down = true;
    await tester.pumpWidget(
      MyApp(
        settings: settings,
        hubAt: _hubAt,
        finder: _FakeFinder(),
        scan: (_) async => null,
        shortcuts: LaunchShortcuts(),
        openRoborock: _openRoborock,
        playerFor: (hub, camera) {
          final player = _FakePlayer(camera);
          _players.add(player);
          return player;
        },
      ),
    );
    await tester.pumpAndSettle();
    await _openCameras(tester);
    expect(find.text("Can't reach the hub at $address."), findsOneWidget);

    _hub(address).down = false;
    await tester.tap(find.text('Retry'));
    await tester.pump();
    await _allPlaying(tester);
    expect(find.text('Garage'), findsOneWidget);
  });

  group('the Settings screen', () {
    const saved = {'hubAddress': '192.168.1.10:8443', 'hubPin': _pin};
    Set<String> startScreen(WidgetTester tester) => tester
        .widget<SegmentedButton<String>>(
          find.byKey(const ValueKey('start-screen')),
        )
        .selected;

    testWidgets('has the hub, then the start screen, Home at first', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      await tester.tap(find.byTooltip('Settings'));
      await tester.pumpAndSettle();
      expect(find.widgetWithText(AppBar, 'Settings'), findsOneWidget);
      expect(
        tester.getTopLeft(find.text('Start screen')).dy,
        greaterThan(tester.getTopLeft(find.text('Scan pairing code')).dy),
      );
      expect(startScreen(tester), {'home'});
    });

    testWidgets('choosing a start screen saves it; Home clears it', (
      tester,
    ) async {
      final settings = await _pumpApp(tester, saved: saved);
      await tester.tap(find.byTooltip('Settings'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Garage door'));
      await tester.pumpAndSettle();
      expect(settings.startScreen, HomeShortcut.garageDoor);
      expect(startScreen(tester), {'garage-door'});
      await tester.tap(find.text('Home').last);
      await tester.pumpAndSettle();
      expect(settings.startScreen, isNull);
      expect(startScreen(tester), {'home'});
    });

    testWidgets('first-run pairing has no start screen', (tester) async {
      await _pumpApp(tester);
      expect(find.widgetWithText(AppBar, 'Hub'), findsOneWidget);
      expect(find.text('Start screen'), findsNothing);
    });

    testWidgets('shows the paired hub, and only a way to pair again', (
      tester,
    ) async {
      await _pumpApp(
        tester,
        saved: {
          'hubName': 'hub',
          'hubAddress': '192.168.1.10:8443',
          'hubPin': _pin,
        },
      );
      await tester.tap(find.byIcon(Icons.settings));
      await tester.pumpAndSettle();
      final paired = find.byKey(const ValueKey('paired-hub'));
      expect(
        find.descendant(of: paired, matching: find.text('hub')),
        findsOneWidget,
      );
      expect(
        find.descendant(of: paired, matching: find.text('192.168.1.10:8443')),
        findsOneWidget,
      );
      expect(find.text('Scan pairing code'), findsOneWidget);
      expect(find.text('Hub address'), findsNothing);
      expect(find.text('Connect'), findsNothing);
    });

    testWidgets('a scan that fails leaves the paired hub as it was', (
      tester,
    ) async {
      final settings = await _pumpApp(
        tester,
        saved: {'hubAddress': '192.168.1.10:8443', 'hubPin': _pin},
      );
      await tester.tap(find.byIcon(Icons.settings));
      await tester.pumpAndSettle();
      _hub('192.168.1.90:8443').pairError = 'Wrong pairing code.';
      _scanned =
          'homecommand://pair?hub=NEW&ca=bmV3&code=x&addr=192.168.1.90%3A8443';
      await tester.tap(find.text('Scan pairing code'));
      await tester.pumpAndSettle();
      expect(find.text('Wrong pairing code.'), findsOneWidget);
      expect(settings.hubAddress, '192.168.1.10:8443');
      expect(settings.hubPin, _pin);
      // A hub paired before names were kept.
      expect(
        find.descendant(
          of: find.byKey(const ValueKey('paired-hub')),
          matching: find.text('Hub'),
        ),
        findsOneWidget,
      );
    });
  });

  group('starting', () {
    const channel = MethodChannel('homecommand/shortcuts');

    /// Starts as if `ShortcutChannel.kt` had [shortcut] from the launcher.
    Future<HomeShortcut?> startWith(
      WidgetTester tester,
      String? shortcut, {
      HomeShortcut? startScreen,
    }) async {
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        channel,
        (call) async => call.method == 'take' ? shortcut : null,
      );
      addTearDown(
        () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          channel,
          null,
        ),
      );
      final shortcuts = await launchShortcuts(startScreen: startScreen);
      addTearDown(shortcuts.dispose);
      return shortcuts.take();
    }

    testWidgets('opens the start screen', (tester) async {
      expect(
        await startWith(tester, null, startScreen: HomeShortcut.lights),
        HomeShortcut.lights,
      );
    });

    testWidgets('a launcher shortcut wins over the start screen', (
      tester,
    ) async {
      expect(
        await startWith(
          tester,
          'garage-door',
          startScreen: HomeShortcut.lights,
        ),
        HomeShortcut.garageDoor,
      );
    });

    testWidgets('with neither, stays on Home', (tester) async {
      expect(await startWith(tester, null), isNull);
    });
  });
}
