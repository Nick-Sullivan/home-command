/// The home hub, as the app sees it: the only thing the app talks to.
library;

/// How a hub name is shown: `water_feature` → `Water feature`.
String titleFromName(String name) {
  final words = name.replaceAll('_', ' ').trim();
  if (words.isEmpty) return name;
  return words[0].toUpperCase() + words.substring(1);
}

/// A camera the hub knows about.
class Camera {
  const Camera({required this.name, required this.live});

  /// The hub's name for it, e.g. `water_feature`.
  final String name;

  /// Whether there's video to watch right now.
  final bool live;

  /// How it's shown: `water_feature` → `Water feature`.
  String get title => titleFromName(name);

  static Camera? fromJson(Object? json) {
    if (json case {'name': String name, 'live': bool live}) {
      return Camera(name: name, live: live);
    }
    return null;
  }

  @override
  bool operator ==(Object other) =>
      other is Camera && other.name == name && other.live == live;

  @override
  int get hashCode => Object.hash(name, live);

  @override
  String toString() => 'Camera($name, live: $live)';
}

/// Where the garage door is. Opening and closing come from the door's
/// camera; when the hub has only the opener's sensor (which knows closed or
/// not), a moving door reads as open.
enum DoorPosition {
  open,
  closed,
  opening,
  closing,
  unknown;

  bool get moving => this == opening || this == closing;
}

/// The garage door, as the hub last saw it.
class GarageDoor {
  const GarageDoor({
    required this.name,
    required this.position,
    required this.online,
    this.camera,
    this.sensor,
    this.seenByCamera,
    this.openPercent,
  });

  final String name;

  /// The camera's reading while it has a picture, otherwise the sensor's.
  final DoorPosition position;

  /// Whether the hub can reach the opener right now.
  final bool online;

  /// The camera that shows the door, if the hub links one.
  final String? camera;

  /// The opener's sensor on its own, if the hub says.
  final DoorPosition? sensor;

  /// The door's camera on its own ([DoorPosition.unknown] while it has no
  /// picture); `null` if no camera watches the door.
  final DoorPosition? seenByCamera;

  /// Roughly how far open the door is, 0–100, while [position] comes from
  /// the camera; `null` otherwise.
  final int? openPercent;

  static DoorPosition _position(String state) => switch (state) {
    'open' => DoorPosition.open,
    'closed' => DoorPosition.closed,
    'opening' => DoorPosition.opening,
    'closing' => DoorPosition.closing,
    _ => DoorPosition.unknown,
  };

  static GarageDoor? fromJson(Object? json) {
    if (json case {
      'name': String name,
      'state': String state,
      'online': bool online,
    }) {
      return GarageDoor(
        name: name,
        position: _position(state),
        online: online,
        camera: switch (json['camera']) {
          final String camera => camera,
          _ => null,
        },
        sensor: switch (json['sensor']) {
          final String sensor => _position(sensor),
          _ => null,
        },
        seenByCamera: switch (json['camera_state']) {
          final String seen => _position(seen),
          _ => null,
        },
        openPercent: switch (json['open_percent']) {
          final int percent => percent,
          _ => null,
        },
      );
    }
    return null;
  }

  @override
  bool operator ==(Object other) =>
      other is GarageDoor &&
      other.name == name &&
      other.position == position &&
      other.online == online &&
      other.camera == camera &&
      other.sensor == sensor &&
      other.seenByCamera == seenByCamera &&
      other.openPercent == openPercent;

  @override
  int get hashCode => Object.hash(
    name,
    position,
    online,
    camera,
    sensor,
    seenByCamera,
    openPercent,
  );

  @override
  String toString() =>
      'GarageDoor($name, $position, online: $online, camera: $camera, '
      'sensor: $sensor, seenByCamera: $seenByCamera, '
      'openPercent: $openPercent)';
}

/// A light on a smart plug, as the hub last saw it.
class Light {
  const Light({
    required this.name,
    required this.on,
    required this.online,
    this.camera,
  });

  /// The hub's name for it, e.g. `driveway_lights`.
  final String name;

  /// `null` until the hub has read the plug.
  final bool? on;

  /// Whether the hub can reach the plug right now.
  final bool online;

  /// The camera that shows what the light lights, if the hub links one.
  final String? camera;

  String get title => titleFromName(name);

  static Light? fromJson(Object? json) {
    if (json case {'name': String name, 'online': bool online}) {
      return Light(
        name: name,
        on: switch (json['on']) {
          final bool on => on,
          _ => null,
        },
        online: online,
        camera: switch (json['camera']) {
          final String camera => camera,
          _ => null,
        },
      );
    }
    return null;
  }

  @override
  bool operator ==(Object other) =>
      other is Light &&
      other.name == name &&
      other.on == on &&
      other.online == online &&
      other.camera == camera;

  @override
  int get hashCode => Object.hash(name, on, online, camera);

  @override
  String toString() =>
      'Light($name, on: $on, online: $online, camera: $camera)';
}

/// One side of a WebRTC handshake.
typedef SessionDescription = ({String type, String sdp});

/// Something went wrong talking to the hub; [message] is fit to show.
class HubException implements Exception {
  const HubException(this.message);

  final String message;

  @override
  String toString() => message;
}

/// The hub didn't answer at all (as opposed to answering with an error):
/// the way to it may be what's wrong.
class HubUnreachableException extends HubException {
  const HubUnreachableException(super.message);
}

abstract interface class Hub {
  /// Whether the hub answers at all; never throws. Needs no pairing.
  Future<bool> isUp();

  /// Pairs this phone with the hub, using the one-time [code] from its
  /// pairing QR code. Afterwards the hub answers this phone.
  Future<void> pair(String code);

  /// The cameras, in the order to show them.
  Future<List<Camera>> cameras();

  /// The hub's answer to a WebRTC [offer] for [camera]'s video.
  Future<SessionDescription> answer(String camera, SessionDescription offer);

  /// The garage door as last seen.
  Future<GarageDoor> garageDoor();

  /// Opens or closes the garage door ([to] is open or closed). Completes
  /// once it gets there, which takes up to a minute; throws if it doesn't.
  Future<GarageDoor> moveGarageDoor(DoorPosition to);

  /// The lights, in the order to show them.
  Future<List<Light>> lights();

  /// Switches the light called [name] on or off. Completes once the plug
  /// reads back switched; throws if it doesn't.
  Future<Light> switchLight(String name, {required bool on});
}
