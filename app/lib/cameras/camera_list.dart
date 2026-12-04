import 'package:flutter/material.dart';

import '../hub/hub.dart';
import '../video/stream_player.dart';
import 'camera_view.dart';

/// The hub's cameras. Ones without video right now are greyed out.
class CameraList extends StatefulWidget {
  const CameraList({super.key, required this.hub, required this.playerFor});

  final Hub hub;
  final StreamPlayerFactory playerFor;

  @override
  State<CameraList> createState() => _CameraListState();
}

class _CameraListState extends State<CameraList> {
  List<Camera>? _cameras;
  String? _error;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(CameraList old) {
    super.didUpdateWidget(old);
    if (old.hub != widget.hub) {
      _cameras = null;
      _load();
    }
  }

  Future<void> _load() async {
    setState(() => _error = null);
    try {
      final cameras = await widget.hub.cameras();
      if (mounted) setState(() => _cameras = cameras);
    } on HubException catch (e) {
      if (!mounted) return;
      setState(() => _error = e.message);
      // With a list already showing, keep it and say what went wrong.
      if (_cameras != null) {
        ScaffoldMessenger.of(
          context,
        ).showSnackBar(SnackBar(content: Text(e.message)));
      }
    }
  }

  void _open(Camera camera) {
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => CameraView(
          camera: camera,
          player: widget.playerFor(widget.hub, camera.name),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Cameras')),
      body: _body(),
    );
  }

  Widget _body() {
    final cameras = _cameras;
    if (cameras == null) {
      final error = _error;
      if (error == null) {
        return const Center(child: CircularProgressIndicator());
      }
      return _Problem(message: error, onRetry: _load);
    }
    return RefreshIndicator(
      onRefresh: _load,
      child: ListView(
        children: [
          for (final camera in cameras)
            ListTile(
              key: ValueKey(('camera', camera.name)),
              leading: Icon(
                camera.live ? Icons.videocam_outlined : Icons.videocam_off,
              ),
              title: Text(camera.title),
              enabled: camera.live,
              onTap: () => _open(camera),
            ),
        ],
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
