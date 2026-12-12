import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:home_command/hub/hub.dart';
import 'package:home_command/hub/hub_finder.dart';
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

  @override
  Future<List<Camera>> cameras() async {
    if (down) throw HubException("Can't reach the hub at $address.");
    return cameraList;
  }

  @override
  Future<SessionDescription> answer(String camera, SessionDescription offer) =>
      throw UnimplementedError('the fake player never asks');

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
    if (down) throw HubException("Can't reach the hub at $address.");
    return door;
  }

  @override
  Future<GarageDoor> moveGarageDoor(DoorPosition to) async {
    moves.add(to);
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
    if (down) throw HubException("Can't reach the hub at $address.");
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

_FakeHub _hubAt(String address) =>
    _hubs.putIfAbsent(address, () => _FakeHub(address));

Future<AppSettings> _pumpApp(
  WidgetTester tester, {
  Map<String, Object> saved = const {},
}) async {
  tester.view.physicalSize = const Size(1080, 2220);
  tester.view.devicePixelRatio = 2.75;
  addTearDown(tester.view.reset);
  _hubs = {};
  _players = [];
  _finder = _FakeFinder();
  SharedPreferences.setMockInitialValues(saved);
  final settings = await AppSettings.open();
  addTearDown(settings.dispose);
  await tester.pumpWidget(
    MyApp(
      settings: settings,
      hubAt: _hubAt,
      finder: _finder,
      playerFor: (hub, camera) {
        final player = _FakePlayer(camera);
        _players.add(player);
        return player;
      },
    ),
  );
  await tester.pumpAndSettle();
  return settings;
}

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
  for (final player in _players) {
    player.set(StreamState.playing);
  }
  await tester.pumpAndSettle();
}

/// Lets a page push finish. Not pumpAndSettle: the connecting spinner never
/// settles.
Future<void> _openTransition(WidgetTester tester) async {
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 500));
}

void main() {
  group('first run', () {
    testWidgets('asks for the hub, then goes Home; Cameras lists them', (
      tester,
    ) async {
      final settings = await _pumpApp(tester);
      expect(find.text('Hub address'), findsOneWidget);

      await tester.enterText(
        find.byKey(const ValueKey('hub-address')),
        ' 10.0.2.2:8080 ',
      );
      await tester.tap(find.text('Connect'));
      await tester.pumpAndSettle();

      expect(settings.hubAddress, '10.0.2.2:8080');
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

    testWidgets('an unreachable hub says so, and nothing is saved', (
      tester,
    ) async {
      final settings = await _pumpApp(tester);
      _hubAt('10.0.0.9:8080').down = true;
      await tester.enterText(
        find.byKey(const ValueKey('hub-address')),
        '10.0.0.9:8080',
      );
      await tester.tap(find.text('Connect'));
      await tester.pumpAndSettle();

      expect(find.text("Can't reach the hub at 10.0.0.9:8080."), findsOne);
      expect(settings.hubAddress, isNull);
      expect(find.text('Home'), findsNothing);
    });
  });

  group('home', () {
    const saved = {'hubAddress': '192.168.1.10:8080'};

    testWidgets('has Cameras and Garage door side by side, then Lights', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      expect(find.text('Home'), findsOneWidget);
      for (final tile in ['cameras', 'garage-door', 'lights']) {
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
      // Lights starts the next row, under Cameras.
      expect(
        tester.getCenter(_homeTile('lights')).dx,
        tester.getCenter(_homeTile('cameras')).dx,
      );
      expect(
        tester.getCenter(_homeTile('lights')).dy,
        greaterThan(tester.getCenter(_homeTile('cameras')).dy),
      );
    });
  });

  group('lights', () {
    const saved = {'hubAddress': '192.168.1.10:8080'};
    Finder light(String name) => find.byKey(ValueKey(('light', name)));
    SwitchListTile tile(WidgetTester tester, String name) =>
        tester.widget<SwitchListTile>(light(name));

    /// From Home into Lights, with the hub reporting [as].
    Future<_FakeHub> openLights(WidgetTester tester, {List<Light>? as}) async {
      await _pumpApp(tester, saved: saved);
      final hub = _hubAt('192.168.1.10:8080');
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
      expect(_players, isEmpty);
      await leave(tester);
    });

    testWidgets('the lights\' camera plays above them, and stops on leaving', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      _hubAt('192.168.1.10:8080').lightList = const [
        Light(
          name: 'driveway_lights',
          on: false,
          online: true,
          camera: 'front',
        ),
      ];
      await tester.tap(_homeTile('lights'));
      // Not pumpAndSettle: the connecting spinner never settles.
      await _openTransition(tester);

      final player = _players.single;
      expect(player.camera, 'front');
      expect(player.starts, 1);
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
      expect(_players, hasLength(1));

      player.set(StreamState.playing);
      await leave(tester);
      expect(player.disposed, isTrue);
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
      final hub = _hubAt('192.168.1.10:8080')..down = true;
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
    const saved = {'hubAddress': '192.168.1.10:8080'};
    Finder part(String name) => find.byKey(ValueKey(('garage-door', name)));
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
      final hub = _hubAt('192.168.1.10:8080');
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

    testWidgets('shows Closed with an Open button', (tester) async {
      await openDoor(tester);
      expect(find.text('Garage door'), findsWidgets);
      expect(stateText(tester), 'Closed');
      expect(buttonText(tester), 'Open');
      expect(buttonEnabled(tester), isTrue);
      // No camera linked: no video.
      expect(part('camera'), findsNothing);
      expect(_players, isEmpty);
      await leave(tester);
    });

    testWidgets('the door\'s camera plays above it, and stops on leaving', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      _hubAt('192.168.1.10:8080').door = const GarageDoor(
        name: 'garage_door',
        position: DoorPosition.closed,
        online: true,
        camera: 'garage',
      );
      await tester.tap(_homeTile('garage-door'));
      // Not pumpAndSettle: the connecting spinner never settles.
      await _openTransition(tester);

      final player = _players.single;
      expect(player.camera, 'garage');
      expect(player.starts, 1);
      expect(part('camera'), findsOneWidget);
      player.set(StreamState.playing);
      await tester.pump();
      expect(find.byKey(const ValueKey('fake-video')), findsOneWidget);
      // Video on top, then the state and the button.
      expect(
        tester.getRect(part('camera')).bottom,
        lessThanOrEqualTo(tester.getRect(part('state')).top),
      );
      expect(stateText(tester), 'Closed');
      expect(buttonText(tester), 'Open');

      await leave(tester);
      expect(player.disposed, isTrue);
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

    testWidgets('a hub that is down says so', (tester) async {
      await _pumpApp(tester, saved: saved);
      _hubAt('192.168.1.10:8080').down = true;
      await tester.tap(_homeTile('garage-door'));
      await tester.pumpAndSettle();
      expect(find.text("Can't reach the hub at 192.168.1.10:8080."), findsOne);
      await leave(tester);
    });
  });

  group('with a hub', () {
    const saved = {'hubAddress': '192.168.1.10:8080'};

    Finder videoIn(String camera) => find.descendant(
      of: _camera(camera),
      matching: find.byKey(const ValueKey('fake-video')),
    );
    Finder title(String text) =>
        find.descendant(of: find.byType(AppBar), matching: find.text(text));

    testWidgets('every live camera plays in the grid; leaving stops them', (
      tester,
    ) async {
      await _pumpApp(tester, saved: saved);
      await tester.tap(_homeTile('cameras'));
      await _openTransition(tester);

      expect(_players.map((p) => p.camera), ['front', 'garage']);
      expect(_players.map((p) => p.starts), [1, 1]);
      expect(find.byType(CircularProgressIndicator), findsNWidgets(2));

      await _allPlaying(tester);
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
      expect(_players.every((p) => p.disposed), isTrue);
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
      _hubAt('192.168.1.10:8080').cameraList = const [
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
      _hubAt('192.168.1.10:8080').down = true;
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

    testWidgets('the hub address is changed from Home; Cameras then lists '
        'the new hub\'s', (tester) async {
      final settings = await _pumpApp(tester, saved: saved);
      _hubAt('192.168.1.50:8080').cameraList = const [
        Camera(name: 'water_feature', live: true),
      ];
      await tester.tap(find.byIcon(Icons.settings));
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byKey(const ValueKey('hub-address')),
        '192.168.1.50:8080',
      );
      await tester.tap(find.text('Connect'));
      await tester.pumpAndSettle();

      expect(settings.hubAddress, '192.168.1.50:8080');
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
    SharedPreferences.setMockInitialValues({'hubAddress': address});
    final settings = await AppSettings.open();
    _hubAt(address).down = true;
    await tester.pumpWidget(
      MyApp(
        settings: settings,
        hubAt: _hubAt,
        finder: _FakeFinder(),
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

    _hubAt(address).down = false;
    await tester.tap(find.text('Retry'));
    await tester.pump();
    await _allPlaying(tester);
    expect(find.text('Garage'), findsOneWidget);
  });

  group('finding hubs', () {
    Finder foundHub(String name) => find.byKey(ValueKey(('found-hub', name)));

    testWidgets('a hub on the network is listed; tapping it connects', (
      tester,
    ) async {
      final settings = await _pumpApp(tester);
      expect(_finder.searches, 1);

      _finder.see(const [
        FoundHub(name: 'LAPTOP', addresses: ['192.168.1.10:8080']),
      ]);
      await tester.pumpAndSettle();
      expect(foundHub('LAPTOP'), findsOneWidget);
      expect(find.text('192.168.1.10:8080'), findsWidgets);
      // Found, so the searching bar has gone.
      expect(find.byKey(const ValueKey('searching')), findsNothing);
      // Above the field for typing one in.
      expect(
        tester.getRect(foundHub('LAPTOP')).top,
        lessThan(tester.getRect(find.byKey(const ValueKey('hub-address'))).top),
      );

      await tester.tap(foundHub('LAPTOP'));
      await tester.pumpAndSettle();
      expect(settings.hubAddress, '192.168.1.10:8080');
      expect(find.text('Home'), findsOneWidget);
    });

    testWidgets('only an address that answers is offered', (tester) async {
      await _pumpApp(tester);
      // The WSL address is advertised but unreachable from the phone.
      _hubAt('172.20.0.1:8080').down = true;
      _hubAt('192.168.1.99:8080').down = true;
      _finder.see(const [
        FoundHub(
          name: 'LAPTOP',
          addresses: ['172.20.0.1:8080', '192.168.1.10:8080'],
        ),
        FoundHub(name: 'GONE', addresses: ['192.168.1.99:8080']),
      ]);
      await tester.pumpAndSettle();
      expect(
        find.descendant(
          of: foundHub('LAPTOP'),
          matching: find.text('192.168.1.10:8080'),
        ),
        findsOneWidget,
      );
      expect(foundHub('GONE'), findsNothing);
    });

    testWidgets('a hub that leaves the network drops off the list', (
      tester,
    ) async {
      await _pumpApp(tester);
      _finder.see(const [
        FoundHub(name: 'LAPTOP', addresses: ['192.168.1.10:8080']),
      ]);
      await tester.pumpAndSettle();
      expect(foundHub('LAPTOP'), findsOneWidget);
      _finder.see(const []);
      await tester.pumpAndSettle();
      expect(foundHub('LAPTOP'), findsNothing);
    });

    testWidgets('with none found, the search gives up and typing still works', (
      tester,
    ) async {
      final settings = await _pumpApp(tester);
      await tester.pump(const Duration(seconds: 11));
      expect(find.byKey(const ValueKey('searching')), findsNothing);
      await tester.enterText(
        find.byKey(const ValueKey('hub-address')),
        '10.0.2.2:8080',
      );
      await tester.tap(find.text('Connect'));
      await tester.pumpAndSettle();
      expect(settings.hubAddress, '10.0.2.2:8080');
    });

    testWidgets('the saved hub is ticked when changing hubs', (tester) async {
      await _pumpApp(tester, saved: {'hubAddress': '192.168.1.10:8080'});
      await tester.tap(find.byIcon(Icons.settings));
      await tester.pumpAndSettle();
      // Searching again from the settings screen.
      expect(_finder.searches, 1);
      _finder.see(const [
        FoundHub(name: 'LAPTOP', addresses: ['192.168.1.10:8080']),
        FoundHub(name: 'PI', addresses: ['192.168.1.50:8080']),
      ]);
      await tester.pumpAndSettle();
      Finder tick(String name) => find.descendant(
        of: foundHub(name),
        matching: find.byIcon(Icons.check),
      );
      expect(tick('LAPTOP'), findsOneWidget);
      expect(tick('PI'), findsNothing);
    });
  });
}
