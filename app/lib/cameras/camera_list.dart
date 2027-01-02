import 'package:flutter/material.dart';

import '../hub/hub.dart';
import '../video/live_cameras.dart';
import '../video/stream_player.dart';
import '../video/stream_view.dart';
import 'camera_view.dart';

/// Every camera playing at once, two to a row; tap one to fill the screen.
/// Ones without video right now are greyed out.
class CameraList extends StatefulWidget {
  const CameraList({super.key, required this.cameras});

  final LiveCameras cameras;

  @override
  State<CameraList> createState() => _CameraListState();
}

class _CameraListState extends State<CameraList> {
  @override
  void initState() {
    super.initState();
    widget.cameras.openAll();
    _load();
  }

  Future<void> _load() async {
    final problem = await widget.cameras.load();
    // With a list already showing, keep it and say what went wrong.
    if (problem == null || widget.cameras.list == null || !mounted) return;
    ScaffoldMessenger.of(
      context,
    ).showSnackBar(SnackBar(content: Text(problem)));
  }

  void _open(Camera camera, StreamPlayer player) {
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => CameraView(camera: camera, player: player),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Cameras')),
      body: ListenableBuilder(
        listenable: widget.cameras,
        builder: (context, _) => _body(),
      ),
    );
  }

  Widget _body() {
    final cameras = widget.cameras.list;
    if (cameras == null) {
      final error = widget.cameras.error;
      if (error == null) {
        return const Center(child: CircularProgressIndicator());
      }
      return _Problem(message: error, onRetry: _load);
    }
    return RefreshIndicator(
      onRefresh: _load,
      child: GridView.count(
        // Pull-to-refresh works even when every tile fits on screen.
        physics: const AlwaysScrollableScrollPhysics(),
        crossAxisCount: 2,
        // The cameras' substreams are 4:3 (D1/VGA), so the video fills them.
        childAspectRatio: 4 / 3,
        mainAxisSpacing: 4,
        crossAxisSpacing: 4,
        padding: const EdgeInsets.all(4),
        children: [
          for (final camera in cameras)
            _Tile(
              key: ValueKey(('camera', camera.name)),
              camera: camera,
              player: widget.cameras[camera.name],
              onTap: _open,
            ),
        ],
      ),
    );
  }
}

/// One camera in the grid: its video with its name in a corner, or, without
/// video, a greyed-out placeholder that does nothing when tapped.
class _Tile extends StatelessWidget {
  const _Tile({
    super.key,
    required this.camera,
    required this.player,
    required this.onTap,
  });

  final Camera camera;
  final StreamPlayer? player;
  final void Function(Camera, StreamPlayer) onTap;

  @override
  Widget build(BuildContext context) {
    final player = this.player;
    final theme = Theme.of(context);
    if (player == null) {
      final grey = theme.colorScheme.onSurface.withValues(alpha: 0.38);
      return ColoredBox(
        color: theme.colorScheme.surfaceContainerHighest,
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            Icon(Icons.videocam_off, color: grey),
            const SizedBox(height: 4),
            Text(camera.title, style: TextStyle(color: grey)),
          ],
        ),
      );
    }
    return Material(
      color: Colors.black,
      child: InkWell(
        onTap: () => onTap(camera, player),
        child: Stack(
          fit: StackFit.expand,
          children: [
            StreamView(player: player),
            Positioned(
              left: 0,
              bottom: 0,
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                color: Colors.black54,
                child: Text(
                  camera.title,
                  style: theme.textTheme.labelMedium?.copyWith(
                    color: Colors.white,
                  ),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// A message with a way to try again.
class _Problem extends StatelessWidget {
  const _Problem({required this.message, required this.onRetry});

  final String message;
  final VoidCallback onRetry;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(message, textAlign: TextAlign.center),
            const SizedBox(height: 16),
            FilledButton.tonal(onPressed: onRetry, child: const Text('Retry')),
          ],
        ),
      ),
    );
  }
}
