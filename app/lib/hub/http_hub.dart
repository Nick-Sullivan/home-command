import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:http/http.dart' as http;

import 'hub.dart';
import 'hub_tls.dart';

/// The hub's API on the home network (see `hub/src/api.rs`), over HTTPS
/// checked against the hub CA [pin].
class HttpHub implements Hub {
  HttpHub(
    this.address, {
    required this.pin,
    http.Client? client,
    PhoneKey key = const KeystorePhoneKey(),
    String? unreachable,
  }) : _client = client ?? KeystoreHttpClient(pin),
       _key = key,
       _unreachable = unreachable ?? "Can't reach the hub at $address.";

  /// What a failed connection says.
  final String _unreachable;

  /// `host:port`, e.g. `192.168.1.10:8443`.
  final String address;

  /// Fingerprint of the hub's CA, from the pairing QR code.
  final String pin;
  final http.Client _client;
  final PhoneKey _key;

  static const _timeout = Duration(seconds: 8);

  Uri _uri(String path) => Uri.parse('https://$address$path');

  @override
  Future<void> pair(String code) async {
    final publicKey = await _key.publicKey();
    final signature = await _key.sign(utf8.encode('homecommand-pair:$code'));
    final body = await _send(
      () => _client.post(
        _uri('/api/pair'),
        headers: {'Content-Type': 'application/json'},
        body: jsonEncode({
          'code': code,
          'public_key': base64Encode(publicKey),
          'signature': base64Encode(signature),
        }),
      ),
    );
    final Uint8List certificate, ca;
    try {
      if (body case {'certificate': String c, 'ca': String a}) {
        (certificate, ca) = (base64Decode(c), base64Decode(a));
      } else {
        throw const FormatException();
      }
    } on FormatException {
      throw const HubException('The hub sent a bad reply.');
    }
    await _key.store(certificate: certificate, ca: ca, pin: pin);
  }

  @override
  Future<bool> isUp() async {
    try {
      final response = await _client
          .get(_uri('/api/health'))
          // Quick: it's asked of every address a discovered hub offers.
          .timeout(const Duration(seconds: 3));
      if (response.statusCode != 200) return false;
      return switch (jsonDecode(response.body)) {
        {'ok': true} => true,
        _ => false,
      };
    } on Object {
      return false;
    }
  }

  /// The hub's relay id, and the relay that reaches it from outside the
  /// home (null if it has none): `GET /api/hub`.
  Future<({String id, String? relay})> hubInfo() async {
    final body = await _send(() => _client.get(_uri('/api/hub')));
    if (body case {'id': String id}) {
      return (
        id: id,
        relay: switch (body['relay']) {
          final String relay => relay,
          _ => null,
        },
      );
    }
    throw const HubException('The hub sent a bad reply.');
  }

  @override
  Future<List<Camera>> cameras() async {
    final body = await _send(() => _client.get(_uri('/api/cameras')));
    if (body is! List) throw const HubException('The hub sent a bad reply.');
    return [
      for (final item in body)
        if (Camera.fromJson(item) case final camera?) camera,
    ];
  }

  @override
  Future<SessionDescription> answer(
    String camera,
    SessionDescription offer,
  ) async {
    final body = await _send(
      () => _client.post(
        _uri('/api/cameras/${Uri.encodeComponent(camera)}/webrtc'),
        headers: {'Content-Type': 'application/json'},
        body: jsonEncode({'type': offer.type, 'sdp': offer.sdp}),
      ),
    );
    if (body case {'type': String type, 'sdp': String sdp}) {
      return (type: type, sdp: sdp);
    }
    throw const HubException('The hub sent a bad reply.');
  }

  @override
  Future<GarageDoor> garageDoor() async {
    final body = await _send(() => _client.get(_uri('/api/garage-door')));
    return GarageDoor.fromJson(body) ??
        (throw const HubException('The hub sent a bad reply.'));
  }

  @override
  Future<GarageDoor> moveGarageDoor(DoorPosition to, Press press) async {
    final action = switch (to) {
      DoorPosition.open => 'open',
      DoorPosition.closed => 'close',
      DoorPosition.opening ||
      DoorPosition.closing ||
      DoorPosition.unknown => throw ArgumentError.value(to, 'to'),
    };
    final body = await _send(
      () => _client.post(
        _uri('/api/garage-door'),
        headers: {
          'Content-Type': 'application/json',
          // The hub refuses a command that took too long to arrive, so one
          // held up on the way never moves the door late.
          'X-Sent-At': '${press.at.millisecondsSinceEpoch}',
          'X-Command-Id': press.id,
        },
        body: jsonEncode({'action': action}),
      ),
      // An older hub answers once the door gets there: its 30 s travel
      // time plus a margin.
      timeout: const Duration(seconds: 70),
    );
    return GarageDoor.fromJson(body) ??
        (throw const HubException('The hub sent a bad reply.'));
  }

  @override
  Future<Vacuum> vacuum() async {
    final body = await _send(() => _client.get(_uri('/api/vacuum')));
    return Vacuum.fromJson(body) ??
        (throw const HubException('The hub sent a bad reply.'));
  }

  @override
  Future<List<Light>> lights() async {
    final body = await _send(() => _client.get(_uri('/api/lights')));
    if (body is! List) throw const HubException('The hub sent a bad reply.');
    return [
      for (final item in body)
        if (Light.fromJson(item) case final light?) light,
    ];
  }

  @override
  Future<Light> switchLight(String name, {required bool on}) async {
    final body = await _send(
      () => _client.post(
        _uri('/api/lights/${Uri.encodeComponent(name)}'),
        headers: {'Content-Type': 'application/json'},
        body: jsonEncode({'on': on}),
      ),
    );
    return Light.fromJson(body) ??
        (throw const HubException('The hub sent a bad reply.'));
  }

  /// Sends a request and decodes the JSON reply, turning every failure into
  /// a [HubException].
  Future<Object?> _send(
    Future<http.Response> Function() request, {
    Duration timeout = _timeout,
  }) async {
    final http.Response response;
    try {
      response = await request().timeout(timeout);
    } on TimeoutException {
      throw HubUnreachableException(_unreachable);
    } on http.ClientException {
      throw HubUnreachableException(_unreachable);
    }
    final Object? body;
    try {
      body = jsonDecode(response.body);
    } on FormatException {
      throw const HubException('The hub sent a bad reply.');
    }
    if (response.statusCode != 200) {
      if (body case {'error': String error}) throw HubException(error);
      throw HubException('The hub said ${response.statusCode}.');
    }
    return body;
  }
}
