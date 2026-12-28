/// The home hub, as the app sees it: the only thing the app talks to.
library;

import 'dart:math';

import 'package:flutter/foundation.dart';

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

/// One press of the garage door's button. Every copy of it that's sent
/// carries the same [id] and time, so the hub runs it once.
class Press {
  Press({required this.id, required this.at});

  Press.now() : this(id: _randomId(), at: DateTime.now());

  final String id;
  final DateTime at;

  /// The hub refuses a press older than this (`COMMAND_MAX_AGE` in
  /// `hub/src/api.rs`): from then on it can't move the door any more.
  static const lasts = Duration(seconds: 15);

  static String _randomId() {
    final random = Random.secure();
    return [
      for (var i = 0; i < 16; i++)
        random.nextInt(256).toRadixString(16).padLeft(2, '0'),
    ].join();
  }
}

enum MoveStep { sending, moving, done, failed }

/// A move of the garage door, as the hub reports it.
class DoorMove {
  const DoorMove({required this.id, required this.step, this.error});

  /// The [Press] it's for; `null` from an older app.
  final String? id;
  final MoveStep step;

  /// Why it failed.
  final String? error;

  static DoorMove? fromJson(Object? json) {
    if (json case {'state': String state}) {
      return DoorMove(
        id: switch (json['id']) {
          final String id => id,
          _ => null,
        },
        step: switch (state) {
          'sending' => MoveStep.sending,
          'moving' => MoveStep.moving,
          'failed' => MoveStep.failed,
          _ => MoveStep.done,
        },
        error: switch (json['error']) {
          final String error => error,
          _ => null,
        },
      );
    }
    return null;
  }

  @override
  bool operator ==(Object other) =>
      other is DoorMove &&
      other.id == id &&
      other.step == step &&
      other.error == error;

  @override
  int get hashCode => Object.hash(id, step, error);

  @override
  String toString() => 'DoorMove($id, $step, error: $error)';
}

/// The garage door, as the hub last saw it.
class GarageDoor {
  const GarageDoor({
    required this.name,
    required this.position,
    required this.online,
    this.camera,
    this.moreCameras = const [],
    this.sensor,
    this.seenByCamera,
    this.openPercent,
    this.knowsPresses = false,
    this.move,
  });

  final String name;

  /// The camera's reading while it has a picture, otherwise the sensor's.
  final DoorPosition position;

  /// Whether the hub can reach the opener right now.
  final bool online;

  /// The camera that shows the door, if the hub links one.
  final String? camera;

  /// Other cameras to show above it.
  final List<String> moreCameras;

  /// The opener's sensor on its own, if the hub says.
  final DoorPosition? sensor;

  /// The door's camera on its own ([DoorPosition.unknown] while it has no
  /// picture); `null` if no camera watches the door.
  final DoorPosition? seenByCamera;

  /// Roughly how far open the door is, 0–100, while [position] comes from
  /// the camera; `null` otherwise.
  final int? openPercent;

  /// Whether the hub runs each [Press] once, so it's safe to send again.
  /// An older hub would take each copy as another command.
  final bool knowsPresses;

  /// The latest move an app asked for, if any.
  final DoorMove? move;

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
        moreCameras: switch (json['more_cameras']) {
          final List<dynamic> names => names.whereType<String>().toList(),
          _ => const [],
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
        knowsPresses: json.containsKey('move'),
        move: DoorMove.fromJson(json['move']),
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
      listEquals(other.moreCameras, moreCameras) &&
      other.sensor == sensor &&
      other.seenByCamera == seenByCamera &&
      other.openPercent == openPercent &&
      other.knowsPresses == knowsPresses &&
      other.move == move;

  @override
  int get hashCode => Object.hash(
    name,
    position,
    online,
    camera,
    Object.hashAll(moreCameras),
    sensor,
    seenByCamera,
    openPercent,
    knowsPresses,
    move,
  );

  @override
  String toString() =>
      'GarageDoor($name, $position, online: $online, camera: $camera, '
      'sensor: $sensor, seenByCamera: $seenByCamera, '
      'openPercent: $openPercent, move: $move)';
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

/// The robot vacuum, as the hub last saw it.
class Vacuum {
  const Vacuum({
    required this.name,
    required this.online,
    this.state,
    this.battery,
    this.progress,
    this.cleanAreaM2,
    this.cleanSeconds,
    this.error,
    this.dockError,
    this.duid,
  });

  final String name;

  /// Whether the hub can reach the vacuum right now.
  final bool online;

  /// The hub's word for what it's doing, e.g. `emptying_bin`; `null` until
  /// the hub has read it.
  final String? state;

  /// Percent.
  final int? battery;

  /// Percent of the clean done; like the area and time, only while cleaning.
  final int? progress;
  final int? cleanAreaM2;
  final int? cleanSeconds;

  /// The vacuum's own error number, while it has one.
  final int? error;

  /// The same for its dock.
  final int? dockError;

  /// Roborock's own ID for it, if the hub knows it.
  final String? duid;

  static Vacuum? fromJson(Object? json) {
    int? number(Object? value) => value is int ? value : null;
    if (json case {'name': String name, 'online': bool online}) {
      return Vacuum(
        name: name,
        online: online,
        state: switch (json['state']) {
          final String state => state,
          _ => null,
        },
        battery: number(json['battery']),
        progress: number(json['progress']),
        cleanAreaM2: number(json['clean_area_m2']),
        cleanSeconds: number(json['clean_seconds']),
        error: number(json['error']),
        dockError: number(json['dock_error']),
        duid: switch (json['duid']) {
          final String duid => duid,
          _ => null,
        },
      );
    }
    return null;
  }

  @override
  bool operator ==(Object other) =>
      other is Vacuum &&
      other.name == name &&
      other.online == online &&
      other.state == state &&
      other.battery == battery &&
      other.progress == progress &&
      other.cleanAreaM2 == cleanAreaM2 &&
      other.cleanSeconds == cleanSeconds &&
      other.error == error &&
      other.dockError == dockError &&
      other.duid == duid;

  @override
  int get hashCode => Object.hash(
    name,
    online,
    state,
    battery,
    progress,
    cleanAreaM2,
    cleanSeconds,
    error,
    dockError,
    duid,
  );

  @override
  String toString() =>
      'Vacuum($name, $state, online: $online, battery: $battery, '
      'progress: $progress, cleanAreaM2: $cleanAreaM2, '
      'cleanSeconds: $cleanSeconds, error: $error, dockError: $dockError, '
      'duid: $duid)';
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

  /// Opens or closes the garage door ([to] is open or closed) for [press].
  /// Completes once the opener has the command; [GarageDoor.move] then says
  /// how it's going. (A hub that doesn't [GarageDoor.knowsPresses] answers
  /// once the door gets there, up to a minute later.) After a
  /// [HubUnreachableException] the command may or may not have arrived.
  Future<GarageDoor> moveGarageDoor(DoorPosition to, Press press);

  /// The lights, in the order to show them.
  Future<List<Light>> lights();

  /// Switches the light called [name] on or off. Completes once the plug
  /// reads back switched; throws if it doesn't.
  Future<Light> switchLight(String name, {required bool on});

  /// The vacuum as last seen.
  Future<Vacuum> vacuum();
}
