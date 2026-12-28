import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:home_command/hub/http_hub.dart';
import 'package:home_command/hub/hub.dart';
import 'package:home_command/hub/hub_finder.dart';
import 'package:home_command/hub/hub_tls.dart';
import 'package:home_command/hub/pairing_code.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// Stands in for the Keystore: "signs" by prefixing, and keeps what it's
/// given.
class _FakeKey implements PhoneKey {
  ({Uint8List certificate, Uint8List ca, String pin})? stored;

  @override
  Future<Uint8List> publicKey() async => Uint8List.fromList([1, 2, 3]);

  @override
  Future<Uint8List> sign(Uint8List message) async =>
      Uint8List.fromList([...utf8.encode('signed:'), ...message]);

  @override
  Future<void> store({
    required Uint8List certificate,
    required Uint8List ca,
    required String pin,
  }) async => stored = (certificate: certificate, ca: ca, pin: pin);
}

/// Replies shaped like the real hub API (`hub/src/api.rs`, checked live
/// against the hub on 2026-11-29; `/api/pair` against the hub's own tests in
/// `hub/tests/pairing.rs`).
void main() {
  group('pairing', () {
    test(
      'sends the key and the signed code, then keeps the certificate',
      () async {
        late http.Request sent;
        final key = _FakeKey();
        final hub = HttpHub(
          '192.168.1.10:8443',
          pin: 'the-pin',
          key: key,
          client: MockClient((req) async {
            sent = req;
            return http.Response(
              '{"name":"nick-pixel","certificate":"BAU=","ca":"Bgc="}',
              200,
            );
          }),
        );
        await hub.pair('c0de');
        expect(sent.method, 'POST');
        expect(sent.url.toString(), 'https://192.168.1.10:8443/api/pair');
        expect(jsonDecode(sent.body), {
          'code': 'c0de',
          'public_key': base64Encode([1, 2, 3]),
          'signature': base64Encode(
            utf8.encode('signed:homecommand-pair:c0de'),
          ),
        });
        expect(key.stored?.certificate, [4, 5]);
        expect(key.stored?.ca, [6, 7]);
        expect(key.stored?.pin, 'the-pin');
      },
    );

    test('the hub\'s refusal is passed on and nothing is kept', () async {
      final key = _FakeKey();
      final hub = HttpHub(
        'h:8443',
        pin: 'p',
        key: key,
        client: MockClient(
          (_) async => http.Response('{"error":"Wrong pairing code."}', 403),
        ),
      );
      await expectLater(
        hub.pair('nope'),
        throwsA(
          isA<HubException>().having(
            (e) => e.message,
            'message',
            'Wrong pairing code.',
          ),
        ),
      );
      expect(key.stored, isNull);
    });

    test('a garbled certificate is a bad reply', () async {
      final key = _FakeKey();
      final hub = HttpHub(
        'h:8443',
        pin: 'p',
        key: key,
        client: MockClient(
          (_) async => http.Response('{"certificate":"%%%","ca":"Bgc="}', 200),
        ),
      );
      await expectLater(hub.pair('c'), throwsA(isA<HubException>()));
      expect(key.stored, isNull);
    });

    test('codes from hub pair are read; anything else is not', () {
      // As `hub pair` prints it (see `links_carry_everything_escaped` in
      // hub/src/pairing.rs).
      final code = PairingCode.parse(
        'homecommand://pair?hub=Home+hub&ca=abc-_&code=c0de'
        '&addr=192.168.1.10%3A8443&addr=10.0.0.5%3A8443',
      )!;
      expect(code.hubName, 'Home hub');
      expect(code.fingerprint, 'abc-_');
      expect(code.code, 'c0de');
      expect(code.addresses, ['192.168.1.10:8443', '10.0.0.5:8443']);

      for (final bad in [
        'https://example.com/?ca=a&code=b',
        'homecommand://pair?ca=a',
        'homecommand://pair?code=b',
        'homecommand://other?ca=a&code=b',
        'not a link',
      ]) {
        expect(PairingCode.parse(bad), isNull, reason: bad);
      }
    });
  });

  test('cameras are read in order, skipping malformed entries', () async {
    late Uri asked;
    final hub = HttpHub(
      '192.168.1.10:8080',
      pin: 'pin',
      client: MockClient((req) async {
        asked = req.url;
        return http.Response(
          '[{"name":"front","live":true},{"name":"alfresco","live":false},'
          '{"oops":1},{"name":"water_feature","live":true}]',
          200,
        );
      }),
    );
    expect(await hub.cameras(), const [
      Camera(name: 'front', live: true),
      Camera(name: 'alfresco', live: false),
      Camera(name: 'water_feature', live: true),
    ]);
    expect(asked.toString(), 'https://192.168.1.10:8080/api/cameras');
  });

  test('an offer is posted as JSON and the answer comes back', () async {
    late http.Request sent;
    final hub = HttpHub(
      'h:8080',
      pin: 'pin',
      client: MockClient((req) async {
        sent = req;
        return http.Response('{"type":"answer","sdp":"v=0 answer"}', 200);
      }),
    );
    final answer = await hub.answer('garage', (type: 'offer', sdp: 'v=0 x'));
    expect(answer, (type: 'answer', sdp: 'v=0 answer'));
    expect(sent.method, 'POST');
    expect(sent.url.path, '/api/cameras/garage/webrtc');
    expect(sent.headers['Content-Type'], startsWith('application/json'));
    expect(jsonDecode(sent.body), {'type': 'offer', 'sdp': 'v=0 x'});
  });

  test('the hub\'s own error message is passed on', () async {
    final hub = HttpHub(
      'h:8080',
      pin: 'pin',
      client: MockClient(
        (_) async =>
            http.Response('{"error":"no camera named \\"porch\\""}', 404),
      ),
    );
    await expectLater(
      hub.answer('porch', (type: 'offer', sdp: 'x')),
      throwsA(
        isA<HubException>().having(
          (e) => e.message,
          'message',
          'no camera named "porch"',
        ),
      ),
    );
  });

  test('an unreachable hub, or a non-JSON reply, is a HubException', () async {
    final unreachable = HttpHub(
      '10.0.0.9:8080',
      pin: 'pin',
      client: MockClient((_) async => throw http.ClientException('refused')),
    );
    await expectLater(
      unreachable.cameras(),
      throwsA(
        isA<HubException>().having(
          (e) => e.message,
          'message',
          "Can't reach the hub at 10.0.0.9:8080.",
        ),
      ),
    );

    final garbled = HttpHub(
      'h:8080',
      pin: 'pin',
      client: MockClient((_) async => http.Response('<html>', 200)),
    );
    await expectLater(garbled.cameras(), throwsA(isA<HubException>()));
  });

  test('camera titles read naturally', () {
    expect(
      const Camera(name: 'water_feature', live: true).title,
      'Water feature',
    );
    expect(const Camera(name: 'garage', live: true).title, 'Garage');
  });

  test('isUp is true only for the hub\'s own health reply', () async {
    HttpHub replying(String body, [int status = 200]) => HttpHub(
      'h:8080',
      pin: 'pin',
      client: MockClient((req) async {
        expect(req.url.path, '/api/health');
        return http.Response(body, status);
      }),
    );
    expect(await replying('{"ok":true}').isUp(), isTrue);
    expect(await replying('{"ok":false}').isUp(), isFalse);
    expect(await replying('<html>').isUp(), isFalse);
    expect(await replying('{"ok":true}', 500).isUp(), isFalse);
    final refused = HttpHub(
      'h:8080',
      pin: 'pin',
      client: MockClient((_) async => throw http.ClientException('refused')),
    );
    expect(await refused.isUp(), isFalse);
  });

  test('the first address of a found hub that answers is used', () async {
    final up = {'192.168.1.10:8080'};
    final tried = <String>[];
    Hub hubAt(String address) => HttpHub(
      address,
      pin: 'pin',
      client: MockClient((_) async {
        tried.add(address);
        return up.contains(address)
            ? http.Response('{"ok":true}', 200)
            : throw http.ClientException('unreachable');
      }),
    );
    const found = FoundHub(
      name: 'LAPTOP',
      addresses: ['172.20.0.1:8080', '192.168.1.10:8080', '10.0.0.5:8080'],
    );
    expect(await reachableAddress(found.addresses, hubAt), '192.168.1.10:8080');
    // Stops at the first that answers.
    expect(tried, ['172.20.0.1:8080', '192.168.1.10:8080']);

    up.clear();
    expect(await reachableAddress(found.addresses, hubAt), isNull);
  });

  test('the garage door is read; unknown states read as unknown', () async {
    String reply = '{"name":"garage_door","state":"closed","online":true}';
    final hub = HttpHub(
      'h:8080',
      pin: 'pin',
      client: MockClient((req) async {
        expect(req.url.path, '/api/garage-door');
        return http.Response(reply, 200);
      }),
    );
    expect(
      await hub.garageDoor(),
      const GarageDoor(
        name: 'garage_door',
        position: DoorPosition.closed,
        online: true,
      ),
    );
    reply = '{"name":"garage_door","state":"unknown","online":false}';
    expect((await hub.garageDoor()).position, DoorPosition.unknown);
    // From the door's camera.
    reply =
        '{"name":"garage_door","state":"closing","source":"camera",'
        '"sensor":"open","online":true}';
    expect((await hub.garageDoor()).position, DoorPosition.closing);
    expect((await hub.garageDoor()).sensor, DoorPosition.open);
    expect((await hub.garageDoor()).seenByCamera, isNull);
    expect((await hub.garageDoor()).moreCameras, isEmpty);
    // An older hub sends no percentage.
    expect((await hub.garageDoor()).openPercent, isNull);
    reply =
        '{"name":"garage_door","state":"opening","source":"camera",'
        '"sensor":"closed","camera_state":"opening","open_percent":45,'
        '"online":true,"camera":"garage","more_cameras":["front"]}';
    expect((await hub.garageDoor()).openPercent, 45);
    expect((await hub.garageDoor()).moreCameras, ['front']);
    reply =
        '{"name":"garage_door","state":"open","source":"sensor",'
        '"sensor":"open","camera_state":"unknown","open_percent":null,'
        '"online":true}';
    expect((await hub.garageDoor()).seenByCamera, DoorPosition.unknown);
    expect((await hub.garageDoor()).openPercent, isNull);
    reply = '{"name":"garage_door","state":"opening","online":true}';
    expect((await hub.garageDoor()).position, DoorPosition.opening);
    reply = '{"name":"garage_door","state":"sideways","online":true}';
    expect((await hub.garageDoor()).position, DoorPosition.unknown);
    reply =
        '{"name":"garage_door","state":"open","online":true,'
        '"camera":"garage"}';
    expect((await hub.garageDoor()).camera, 'garage');
  });

  test('closing posts {"action":"close"} and returns the new state', () async {
    late http.Request sent;
    final hub = HttpHub(
      'h:8080',
      pin: 'pin',
      client: MockClient((req) async {
        sent = req;
        return http.Response(
          '{"name":"garage_door","state":"closed","online":true}',
          200,
        );
      }),
    );
    final press = Press(
      id: '0123456789abcdef',
      at: DateTime.fromMillisecondsSinceEpoch(1700000000123),
    );
    final door = await hub.moveGarageDoor(DoorPosition.closed, press);
    expect(door.position, DoorPosition.closed);
    expect(sent.method, 'POST');
    expect(sent.url.path, '/api/garage-door');
    expect(jsonDecode(sent.body), {'action': 'close'});
    // When it was pressed, so the hub can refuse a late one, and which
    // press it is, so the hub runs it once.
    expect(sent.headers['X-Sent-At'], '1700000000123');
    expect(sent.headers['X-Command-Id'], '0123456789abcdef');
  });

  test('every press has its own ID, in the form the hub takes', () {
    final ids = {for (var i = 0; i < 100; i++) Press.now().id};
    expect(ids, hasLength(100));
    expect(ids, everyElement(matches(RegExp(r'^[0-9a-f]{32}$'))));
  });

  test('the door says how the latest move is going, if the hub does', () {
    GarageDoor read(String more) => GarageDoor.fromJson(
      jsonDecode('{"name":"garage_door","state":"open","online":true$more}')
          as Map<String, dynamic>,
    )!;
    // An older hub.
    expect(read('').knowsPresses, isFalse);
    expect(read('').move, isNull);
    // No move yet.
    expect(read(',"move":null').knowsPresses, isTrue);
    expect(read(',"move":null').move, isNull);
    expect(
      read(
        ',"move":{"id":"abcdefgh","to":"closed","state":"moving","error":null}',
      ).move,
      const DoorMove(id: 'abcdefgh', step: MoveStep.moving),
    );
    expect(
      read(
        ',"move":{"id":null,"to":"closed","state":"failed",'
        '"error":"The door is still open after 45s."}',
      ).move,
      const DoorMove(
        id: null,
        step: MoveStep.failed,
        error: 'The door is still open after 45s.',
      ),
    );
  });

  test('a door that didn\'t get there passes on the hub\'s message', () async {
    final hub = HttpHub(
      'h:8080',
      pin: 'pin',
      client: MockClient(
        (_) async => http.Response(
          '{"error":"The door is still open after 45s.","state":"open"}',
          504,
        ),
      ),
    );
    await expectLater(
      hub.moveGarageDoor(DoorPosition.closed, Press.now()),
      throwsA(
        isA<HubException>().having(
          (e) => e.message,
          'message',
          'The door is still open after 45s.',
        ),
      ),
    );
  });

  // Shaped like `hub/tests/api.rs`; not yet checked against a live hub.
  test('lights are read; on is null until the plug has been read', () async {
    late Uri asked;
    final hub = HttpHub(
      'h:8080',
      pin: 'pin',
      client: MockClient((req) async {
        asked = req.url;
        return http.Response(
          '[{"name":"driveway_lights","on":true,"online":true},'
          '{"name":"porch","on":null,"online":false},{"oops":1}]',
          200,
        );
      }),
    );
    expect(await hub.lights(), const [
      Light(name: 'driveway_lights', on: true, online: true),
      Light(name: 'porch', on: null, online: false),
    ]);
    expect(asked.path, '/api/lights');
    expect(
      const Light(name: 'driveway_lights', on: true, online: true).title,
      'Driveway lights',
    );
  });

  test('the vacuum is read; only what it knows is set', () async {
    late Uri asked;
    var reply = '';
    final hub = HttpHub(
      '192.168.1.10:8443',
      pin: 'pin',
      client: MockClient((req) async {
        asked = req.url;
        return http.Response(reply, 200);
      }),
    );

    reply =
        '{"name":"vacuum","online":true,"state":"cleaning","battery":87,'
        '"progress":44,"clean_area_m2":26,"clean_seconds":1620,'
        '"error":5,"dock_error":38,"duid":"abc123"}';
    expect(
      await hub.vacuum(),
      const Vacuum(
        name: 'vacuum',
        online: true,
        state: 'cleaning',
        battery: 87,
        progress: 44,
        cleanAreaM2: 26,
        cleanSeconds: 1620,
        error: 5,
        dockError: 38,
        duid: 'abc123',
      ),
    );
    expect(asked.path, '/api/vacuum');

    // Before the hub has read it.
    reply =
        '{"name":"vacuum","online":false,"state":null,"battery":null,'
        '"progress":null,"clean_area_m2":null,"clean_seconds":null,'
        '"error":null,"dock_error":null}';
    expect(await hub.vacuum(), const Vacuum(name: 'vacuum', online: false));

    reply = '[]';
    await expectLater(hub.vacuum(), throwsA(isA<HubException>()));
  });

  test('switching posts {"on":...} to that light', () async {
    late http.Request sent;
    final hub = HttpHub(
      'h:8080',
      pin: 'pin',
      client: MockClient((req) async {
        sent = req;
        return http.Response(
          '{"name":"driveway_lights","on":false,"online":true}',
          200,
        );
      }),
    );
    final light = await hub.switchLight('driveway_lights', on: false);
    expect(light.on, isFalse);
    expect(sent.method, 'POST');
    expect(sent.url.path, '/api/lights/driveway_lights');
    expect(jsonDecode(sent.body), {'on': false});
  });

  test('a switch that failed passes on the hub\'s message', () async {
    final hub = HttpHub(
      'h:8080',
      pin: 'pin',
      client: MockClient(
        (_) async => http.Response(
          '{"error":"driveway_lights: the plug didn\'t answer within 5s"}',
          502,
        ),
      ),
    );
    await expectLater(
      hub.switchLight('driveway_lights', on: true),
      throwsA(
        isA<HubException>().having(
          (e) => e.message,
          'message',
          "driveway_lights: the plug didn't answer within 5s",
        ),
      ),
    );
  });
}
