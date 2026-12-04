import 'package:flutter/material.dart';

import '../hub/hub.dart';
import '../video/stream_player.dart';
import '../video/stream_view.dart';

/// One camera's live video, filling the screen.
class CameraView extends StatefulWidget {
  const CameraView({super.key, required this.camera, required this.player});

  final Camera camera;

  /// Owned by this screen: started when it opens, disposed when it closes.
  final StreamPlayer player;

  @override
  State<CameraView> createState() => _CameraViewState();
}

class _CameraViewState extends State<CameraView> {
  @override
  void initState() {
    super.initState();
    widget.player.start();
  }

  @override
  void dispose() {
    widget.player.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      // Video reads best on black, whatever the theme.
      backgroundColor: Colors.black,
      appBar: AppBar(
        title: Text(widget.camera.title),
        backgroundColor: Colors.transparent,
        foregroundColor: Colors.white,
      ),
      extendBodyBehindAppBar: true,
      body: StreamView(player: widget.player),
    );
  }
}
