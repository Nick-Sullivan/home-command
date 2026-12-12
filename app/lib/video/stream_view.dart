import 'package:flutter/material.dart';

import 'stream_player.dart';

/// The shape of the cameras' substreams, which is what go2rtc streams: the
/// NVR's are 352x288 or 704x576. A box this shape shows them with no bars.
const substreamAspectRatio = 352 / 288;

/// A player's video on black: a spinner while connecting, and the reason
/// with Retry if it fails. Starting and disposing the player is the
/// owner's job.
class StreamView extends StatelessWidget {
  const StreamView({super.key, required this.player});

  final StreamPlayer player;

  @override
  Widget build(BuildContext context) {
    return ColoredBox(
      color: Colors.black,
      child: ListenableBuilder(
        listenable: player,
        builder: (context, _) => switch (player.state) {
          StreamState.playing => SizedBox.expand(
            key: const ValueKey('video'),
            child: player.buildView(),
          ),
          StreamState.connecting => const Center(
            child: CircularProgressIndicator(),
          ),
          StreamState.failed => Center(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(
                  player.error ?? '',
                  style: const TextStyle(color: Colors.white),
                ),
                const SizedBox(height: 16),
                FilledButton.tonal(
                  onPressed: player.start,
                  child: const Text('Retry'),
                ),
              ],
            ),
          ),
        },
      ),
    );
  }
}
