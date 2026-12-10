import 'dart:async';
import 'dart:convert';

import 'package:http/http.dart' as http;

import 'hub.dart';

/// The hub's HTTP API on the home network (see `hub/src/api.rs`).
class HttpHub implements Hub {
  HttpHub(this.address, {http.Client? client})
    : _client = client ?? http.Client();

  /// `host:port`, e.g. `192.168.1.10:8080`.
  final String address;
  final http.Client _client;

  static const _timeout = Duration(seconds: 8);

  Uri _uri(String path) => Uri.parse('http://$address$path');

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
  Future<GarageDoor> moveGarageDoor(DoorPosition to) async {
    final action = switch (to) {
      DoorPosition.open => 'open',
      DoorPosition.closed => 'close',
      DoorPosition.unknown => throw ArgumentError.value(to, 'to'),
    };
    final body = await _send(
      () => _client.post(
        _uri('/api/garage-door'),
        headers: {'Content-Type': 'application/json'},
        body: jsonEncode({'action': action}),
      ),
      // The hub answers once the door gets there: its 30 s travel time
      // plus a margin.
      timeout: const Duration(seconds: 70),
    );
    return GarageDoor.fromJson(body) ??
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
      throw HubException("Can't reach the hub at $address.");
    } on http.ClientException {
      throw HubException("Can't reach the hub at $address.");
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
