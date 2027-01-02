import 'dart:async';

import 'package:flutter/material.dart';

import '../cameras/camera_list.dart';
import '../garage/garage_door_screen.dart';
import '../hub/hub.dart';
import '../lights/lights_screen.dart';
import '../vacuum/vacuum_screen.dart';
import '../video/live_cameras.dart';
import '../video/stream_player.dart';
import 'launch_shortcuts.dart';
import 'loading_house.dart';

/// The first screen: one tile per thing the hub looks after. New features
/// get a tile here, and a launcher shortcut if it's worth one
/// (res/xml/shortcuts.xml). Before it, the loading picture while the cameras
/// connect.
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
  late final _cameras = LiveCameras(widget.hub, widget.playerFor);
  late final AppLifecycleListener _lifecycle;

  /// The longest a slow camera, or a hub out of reach, holds up the app.
  static const _longestLoad = Duration(seconds: 8);
  Timer? _loading;

  @override
  void initState() {
    super.initState();
    widget.shortcuts.addListener(_openShortcut);
    _lifecycle = AppLifecycleListener(
      onHide: _cameras.hidden,
      onShow: _cameras.shown,
    );
    _loading = Timer(_longestLoad, _loaded);
    _cameras.addListener(_checkLoaded);
    _cameras.load();
  }

  void _checkLoaded() {
    if (_cameras.ready) _loaded();
  }

  void _loaded() {
    _cameras.removeListener(_checkLoaded);
    _loading?.cancel();
    setState(() => _loading = null);
    // One the app was started with.
    WidgetsBinding.instance.addPostFrameCallback((_) => _openShortcut());
  }

  @override
  void dispose() {
    _loading?.cancel();
    _lifecycle.dispose();
    _cameras.dispose();
    widget.shortcuts.removeListener(_openShortcut);
    super.dispose();
  }

  void _openShortcut() {
    if (!mounted || _loading != null) return;
    final shortcut = widget.shortcuts.take();
    if (shortcut == null) return;
    // From Home, as if its tile were tapped.
    Navigator.of(context).popUntil((route) => route.isFirst);
    _open(shortcut);
  }

  void _open(HomeShortcut shortcut) {
    final hub = widget.hub;
    final screen = switch (shortcut) {
      HomeShortcut.cameras => CameraList(cameras: _cameras),
      HomeShortcut.garageDoor => GarageDoorScreen(hub: hub, cameras: _cameras),
      HomeShortcut.lights => LightsScreen(hub: hub, cameras: _cameras),
    };
    _push(screen);
  }

  void _push(Widget screen) => Navigator.of(
    context,
  ).push(MaterialPageRoute<void>(builder: (_) => screen));

  @override
  Widget build(BuildContext context) {
    if (_loading != null) return const LoadingHouse();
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
