import 'package:flutter/material.dart';

import '../cameras/camera_list.dart';
import '../garage/garage_door_screen.dart';
import '../hub/hub.dart';
import '../lights/lights_screen.dart';
import '../video/stream_player.dart';

/// The first screen: one tile per thing the hub looks after. New features
/// get a tile here.
class HomeScreen extends StatelessWidget {
  const HomeScreen({
    super.key,
    required this.hub,
    required this.playerFor,
    required this.onOpenHubSettings,
  });

  final Hub hub;
  final StreamPlayerFactory playerFor;
  final VoidCallback onOpenHubSettings;

  void _push(BuildContext context, Widget screen) {
    Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => screen));
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Home'),
        actions: [
          IconButton(
            tooltip: 'Hub',
            icon: const Icon(Icons.settings),
            onPressed: onOpenHubSettings,
          ),
        ],
      ),
      body: GridView.count(
        crossAxisCount: 2,
        padding: const EdgeInsets.all(16),
        mainAxisSpacing: 16,
        crossAxisSpacing: 16,
        children: [
          _Tile(
            key: const ValueKey(('home', 'cameras')),
            icon: Icons.videocam_outlined,
            label: 'Cameras',
            onTap: () =>
                _push(context, CameraList(hub: hub, playerFor: playerFor)),
          ),
          _Tile(
            key: const ValueKey(('home', 'garage-door')),
            icon: Icons.garage_outlined,
            label: 'Garage door',
            onTap: () => _push(
              context,
              GarageDoorScreen(hub: hub, playerFor: playerFor),
            ),
          ),
          _Tile(
            key: const ValueKey(('home', 'lights')),
            icon: Icons.lightbulb_outline,
            label: 'Lights',
            onTap: () =>
                _push(context, LightsScreen(hub: hub, playerFor: playerFor)),
          ),
        ],
      ),
    );
  }
}

/// A big, square button: an icon over its name. Without [onTap] it's
/// greyed out.
class _Tile extends StatelessWidget {
  const _Tile({super.key, required this.icon, required this.label, this.onTap});

  final IconData icon;
  final String label;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final enabled = onTap != null;
    final color = enabled
        ? scheme.onSurface
        : scheme.onSurface.withValues(alpha: 0.38);
    return Card.filled(
      clipBehavior: Clip.antiAlias,
      child: InkWell(
        onTap: onTap,
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            Icon(icon, size: 48, color: color),
            const SizedBox(height: 12),
            Text(
              label,
              style: Theme.of(
                context,
              ).textTheme.titleMedium?.copyWith(color: color),
            ),
          ],
        ),
      ),
    );
  }
}
