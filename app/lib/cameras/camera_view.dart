import 'package:flutter/material.dart';

import '../hub/hub.dart';
import '../video/stream_player.dart';
import '../video/stream_view.dart';

/// One camera's live video, filling the screen.
class CameraView extends StatelessWidget {
  const CameraView({super.key, required this.camera, required this.player});

  final Camera camera;

  /// The one the Cameras grid shows, already running.
  final StreamPlayer player;

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      // Video reads best on black, whatever the theme.
      backgroundColor: Colors.black,
      appBar: AppBar(
        title: Text(camera.title),
        backgroundColor: Colors.transparent,
        foregroundColor: Colors.white,
      ),
      extendBodyBehindAppBar: true,
      body: StreamView(player: player),
    );
  }
}
