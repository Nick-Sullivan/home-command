import 'package:flutter/material.dart';

import '../hub/hub.dart';
import '../video/stream_player.dart';
import '../video/stream_view.dart';
import 'lights_controller.dart';

/// The hub's lights, each with a switch, under the camera that shows what
/// they light (if the hub links one).
class LightsScreen extends StatefulWidget {
  const LightsScreen({super.key, required this.hub, required this.playerFor});

  final Hub hub;
  final StreamPlayerFactory playerFor;

  @override
  State<LightsScreen> createState() => _LightsScreenState();
}

class _LightsScreenState extends State<LightsScreen> {
  late final _controller = LightsController(widget.hub);

  /// The lights' camera, started once the hub says which it is. Only the
  /// first light's camera plays: a second video would need scrolling.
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
    if (_player != null) return;
    final camera = _controller.lights
        ?.map((l) => l.camera)
        .whereType<String>()
        .firstOrNull;
    if (camera == null) return;
    _player = widget.playerFor(widget.hub, camera)..start();
  }

  @override
  void dispose() {
    _controller.dispose();
    _player?.dispose();
    super.dispose();
  }

  Future<void> _switch(Light light, bool on) async {
    final problem = await _controller.switchLight(light, on: on);
    if (problem != null && mounted) {
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(SnackBar(content: Text(problem)));
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Lights')),
      body: ListenableBuilder(
        listenable: _controller,
        builder: (context, _) => _body(context),
      ),
    );
  }

  Widget _body(BuildContext context) {
    final lights = _controller.lights;
    final error = _controller.error;
    if (lights == null) {
      if (error == null) {
        return const Center(child: CircularProgressIndicator());
      }
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(error, textAlign: TextAlign.center),
              const SizedBox(height: 16),
              FilledButton.tonal(
                onPressed: _controller.refresh,
                child: const Text('Retry'),
              ),
            ],
          ),
        ),
      );
    }
    final list = ListView(
      children: [
        // Polling failed: the switches below are as last seen.
        if (error != null)
          ListTile(
            key: const ValueKey(('lights', 'error')),
            leading: Icon(
              Icons.error_outline,
              color: Theme.of(context).colorScheme.error,
            ),
            title: Text(error),
          ),
        for (final light in lights) _tile(light, hubUp: error == null),
      ],
    );
    final player = _player;
    if (player == null) return list;
    return Column(
      children: [
        AspectRatio(
          key: const ValueKey(('lights', 'camera')),
          aspectRatio: substreamAspectRatio,
          child: StreamView(player: player),
        ),
        Expanded(child: list),
      ],
    );
  }

  Widget _tile(Light light, {required bool hubUp}) {
    final switchingTo = _controller.switchingTo(light.name);
    final on = switchingTo ?? light.on ?? false;
    final known = hubUp && light.online && light.on != null;
    return SwitchListTile(
      key: ValueKey(('light', light.name)),
      secondary: Icon(on ? Icons.lightbulb : Icons.lightbulb_outline),
      title: Text(light.title),
      subtitle: known ? null : const Text('Not responding'),
      value: on,
      onChanged: known && switchingTo == null
          ? (value) => _switch(light, value)
          : null,
    );
  }
}
