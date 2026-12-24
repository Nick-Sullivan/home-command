import 'package:flutter/material.dart';

import '../hub/hub.dart';
import '../video/stream_player.dart';
import '../video/stream_view.dart';
import 'garage_door_controller.dart';

/// The garage door: its camera (if the hub links one), where it is, and one
/// button to move it the other way.
class GarageDoorScreen extends StatefulWidget {
  const GarageDoorScreen({
    super.key,
    required this.hub,
    required this.playerFor,
  });

  final Hub hub;
  final StreamPlayerFactory playerFor;

  @override
  State<GarageDoorScreen> createState() => _GarageDoorScreenState();
}

class _GarageDoorScreenState extends State<GarageDoorScreen> {
  late final _controller = GarageDoorController(widget.hub);

  /// The door's camera, started once the hub says which it is.
  StreamPlayer? _player;

  @override
  void initState() {
    super.initState();
    // Added before the builder's listener, so the player exists by the
    // time the body rebuilds.
    _controller.addListener(_startVideo);
    _controller.start();
  }

  void _startVideo() {
    final camera = _controller.door?.camera;
    if (camera == null || _player != null) return;
    _player = widget.playerFor(widget.hub, camera)..start();
  }

  @override
  void dispose() {
    _controller.dispose();
    _player?.dispose();
    super.dispose();
  }

  Future<void> _confirmMove(DoorPosition to) async {
    final verb = to == DoorPosition.open ? 'Open' : 'Close';
    final go = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('$verb the garage door?'),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            key: const ValueKey(('garage-door', 'confirm')),
            onPressed: () => Navigator.pop(context, true),
            child: Text(verb),
          ),
        ],
      ),
    );
    if (go == true) await _controller.move(to);
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Garage door')),
      body: ListenableBuilder(
        listenable: _controller,
        builder: (context, _) => _body(context),
      ),
    );
  }

  Widget _body(BuildContext context) {
    final door = _controller.door;
    final error = _controller.error;
    if (door == null) {
      return Center(
        child: error == null
            ? const CircularProgressIndicator()
            : Padding(
                padding: const EdgeInsets.all(24),
                child: Text(error, textAlign: TextAlign.center),
              ),
      );
    }
    final player = _player;
    if (player == null) return Center(child: _controls(context, door));
    return Column(
      children: [
        AspectRatio(
          key: const ValueKey(('garage-door', 'camera')),
          aspectRatio: substreamAspectRatio,
          child: StreamView(player: player),
        ),
        Expanded(
          child: Center(child: _controls(context, door, showIcon: false)),
        ),
      ],
    );
  }

  /// One reading, for the line that compares the camera with the sensor.
  static String _reading(DoorPosition? position, {required String missing}) =>
      switch (position) {
        DoorPosition.open => 'open',
        DoorPosition.closed => 'closed',
        DoorPosition.opening => 'opening',
        DoorPosition.closing => 'closing',
        DoorPosition.unknown || null => missing,
      };

  /// Where the door is and the button. The icon stands in for the camera
  /// when there isn't one.
  Widget _controls(
    BuildContext context,
    GarageDoor door, {
    bool showIcon = true,
  }) {
    final theme = Theme.of(context);
    final error = _controller.error;
    final movingTo = _controller.movingTo;
    final known = door.online && door.position != DoorPosition.unknown;
    final state = switch ((known, door.position)) {
      (false, _) || (_, DoorPosition.unknown) => 'Not responding',
      (_, DoorPosition.open) => 'Open',
      (_, DoorPosition.closed) => 'Closed',
      (_, DoorPosition.opening) => 'Opening',
      (_, DoorPosition.closing) => 'Closing',
    };
    // How far open, only partway: at the ends the state says it.
    final label = switch (door.openPercent) {
      final percent? when known && percent > 0 && percent < 100 =>
        '$state · $percent%',
      _ => state,
    };
    // A move under way: one sent from here, or one the camera sees.
    final moving =
        movingTo ??
        switch (door.position) {
          DoorPosition.opening => DoorPosition.open,
          DoorPosition.closing => DoorPosition.closed,
          _ => null,
        };
    final target = door.position == DoorPosition.open
        ? DoorPosition.closed
        : DoorPosition.open;

    return SingleChildScrollView(
      padding: const EdgeInsets.all(24),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (showIcon) ...[
            Icon(
              switch (door.position) {
                DoorPosition.closed || DoorPosition.unknown => Icons.garage,
                _ => Icons.garage_outlined,
              },
              size: 120,
              color: known
                  ? theme.colorScheme.onSurface
                  : theme.colorScheme.onSurface.withValues(alpha: 0.38),
            ),
            const SizedBox(height: 16),
          ],
          Text(
            label,
            key: const ValueKey(('garage-door', 'state')),
            style: theme.textTheme.headlineMedium,
          ),
          if (door.seenByCamera case final seen?) ...[
            const SizedBox(height: 8),
            Text(
              'Camera: ${_reading(seen, missing: 'no picture')} · '
              'Sensor: ${_reading(door.online ? door.sensor : null, missing: 'not responding')}',
              key: const ValueKey(('garage-door', 'readings')),
              textAlign: TextAlign.center,
              style: theme.textTheme.bodyMedium?.copyWith(
                color: theme.colorScheme.onSurfaceVariant,
              ),
            ),
          ],
          const SizedBox(height: 32),
          SizedBox(
            width: 200,
            height: 56,
            child: FilledButton(
              key: const ValueKey(('garage-door', 'move')),
              onPressed: known && moving == null
                  ? () => _confirmMove(target)
                  : null,
              child: moving == null
                  ? Text(target == DoorPosition.open ? 'Open' : 'Close')
                  : Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        const SizedBox.square(
                          dimension: 18,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        ),
                        const SizedBox(width: 12),
                        Text(switch (moving) {
                          _ when _controller.sending => 'Sending…',
                          DoorPosition.open => 'Opening…',
                          _ => 'Closing…',
                        }),
                      ],
                    ),
            ),
          ),
          if (error != null) ...[
            const SizedBox(height: 16),
            Text(
              error,
              key: const ValueKey(('garage-door', 'error')),
              textAlign: TextAlign.center,
              style: TextStyle(color: theme.colorScheme.error),
            ),
          ] else if (_controller.reconnecting) ...[
            const SizedBox(height: 16),
            Text(
              'Reconnecting…',
              key: const ValueKey(('garage-door', 'reconnecting')),
              style: TextStyle(color: theme.colorScheme.onSurfaceVariant),
            ),
          ],
        ],
      ),
    );
  }
}
