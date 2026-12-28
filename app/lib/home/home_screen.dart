import 'package:flutter/material.dart';

import '../cameras/camera_list.dart';
import '../garage/garage_door_screen.dart';
import '../hub/hub.dart';
import '../lights/lights_screen.dart';
import '../vacuum/vacuum_screen.dart';
import '../video/stream_player.dart';
import 'launch_shortcuts.dart';

/// The first screen: one tile per thing the hub looks after. New features
/// get a tile here, and a launcher shortcut if it's worth one
/// (res/xml/shortcuts.xml).
class HomeScreen extends StatefulWidget {
  const HomeScreen({
    super.key,
    required this.hub,
    required this.playerFor,
    required this.shortcuts,
    required this.openRoborock,
    required this.onOpenSettings,
  });

  final Hub hub;
  final StreamPlayerFactory playerFor;

  /// Screens the launcher's shortcuts ask for.
  final LaunchShortcuts shortcuts;

  /// Opens the Roborock app, on the vacuum with that ID if there is one; false
  /// if it isn't installed.
  final Future<bool> Function(String? duid) openRoborock;
  final VoidCallback onOpenSettings;

  @override
  State<HomeScreen> createState() => _HomeScreenState();
}

class _HomeScreenState extends State<HomeScreen> {
  @override
  void initState() {
    super.initState();
    widget.shortcuts.addListener(_openShortcut);
    // One the app was started with, before Home existed.
    WidgetsBinding.instance.addPostFrameCallback((_) => _openShortcut());
  }

  @override
  void dispose() {
    widget.shortcuts.removeListener(_openShortcut);
    super.dispose();
  }

  void _openShortcut() {
    if (!mounted) return;
    final shortcut = widget.shortcuts.take();
    if (shortcut == null) return;
    // From Home, as if its tile were tapped.
    Navigator.of(context).popUntil((route) => route.isFirst);
    _open(shortcut);
  }

  void _open(HomeShortcut shortcut) {
    final hub = widget.hub;
    final playerFor = widget.playerFor;
    final screen = switch (shortcut) {
      HomeShortcut.cameras => CameraList(hub: hub, playerFor: playerFor),
      HomeShortcut.garageDoor => GarageDoorScreen(
        hub: hub,
        playerFor: playerFor,
      ),
      HomeShortcut.lights => LightsScreen(hub: hub, playerFor: playerFor),
    };
    _push(screen);
  }

  void _push(Widget screen) => Navigator.of(
    context,
  ).push(MaterialPageRoute<void>(builder: (_) => screen));

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Home'),
        actions: [
          IconButton(
            tooltip: 'Settings',
            icon: const Icon(Icons.settings),
            onPressed: widget.onOpenSettings,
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
            onTap: () => _open(HomeShortcut.cameras),
          ),
          _Tile(
            key: const ValueKey(('home', 'garage-door')),
            icon: Icons.garage_outlined,
            label: 'Garage door',
            onTap: () => _open(HomeShortcut.garageDoor),
          ),
          _Tile(
            key: const ValueKey(('home', 'lights')),
            icon: Icons.lightbulb_outline,
            label: 'Lights',
            onTap: () => _open(HomeShortcut.lights),
          ),
          _Tile(
            key: const ValueKey(('home', 'vacuum')),
            icon: Icons.cleaning_services_outlined,
            label: 'Vacuum',
            onTap: () => _push(
              VacuumScreen(hub: widget.hub, openRoborock: widget.openRoborock),
            ),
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
