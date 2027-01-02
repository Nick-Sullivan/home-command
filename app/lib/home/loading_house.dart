import 'dart:async';

import 'package:flutter/material.dart';

/// The app's icon with its garage door rolling down and up (drawn by
/// tool/app_icon), in the middle of the screen.
///
/// It looks exactly like Android's launch screen (`splash_icon.xml`: the
/// animation's first frame, the same size, on the same colour), so the door
/// just starts moving.
class LoadingHouse extends StatelessWidget {
  const LoadingHouse({super.key});

  static const _moving = AssetImage('assets/loading.gif');

  /// The animation's first frame, shown until the animation has loaded.
  static const _still = AssetImage('assets/loading.png');
  static const _size = 192.0;

  /// Loads the still picture, so it's there in the app's first frame. Not the
  /// animation: Flutter only delivers one of those once the app is drawing, so
  /// waiting for it before `runApp` waits for ever.
  static Future<void> precache() {
    final done = Completer<void>();
    final stream = _still.resolve(ImageConfiguration.empty);
    late final ImageStreamListener listener;
    void finish() {
      if (done.isCompleted) return;
      done.complete();
      stream.removeListener(listener);
    }

    listener = ImageStreamListener((info, _) {
      info.dispose();
      finish();
    }, onError: (_, _) => finish()); // start without it
    stream.addListener(listener);
    return done.future.timeout(const Duration(seconds: 1), onTimeout: () {});
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    body: Center(
      child: Image(
        image: _moving,
        width: _size,
        height: _size,
        filterQuality: FilterQuality.medium,
        semanticLabel: 'Loading',
        frameBuilder: (context, house, frame, _) => frame != null
            ? house
            : const Image(
                image: _still,
                width: _size,
                height: _size,
                filterQuality: FilterQuality.medium,
              ),
      ),
    ),
  );
}
