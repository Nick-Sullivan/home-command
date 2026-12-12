import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_webrtc/flutter_webrtc.dart';

import '../hub/hub.dart';

enum StreamState { connecting, playing, failed }

/// Live video of one camera. Abstract so widget tests can stand in for
/// WebRTC, which needs a real device.
abstract class StreamPlayer extends ChangeNotifier {
  StreamState get state;

  /// Why it failed, fit to show; set when [state] is failed.
  String? get error;

  /// Starts (or, after a failure, restarts) the stream.
  Future<void> start();

  /// The video itself; only meaningful while [state] is playing.
  Widget buildView();
}

typedef StreamPlayerFactory = StreamPlayer Function(Hub hub, String camera);

/// Receives a camera's video over WebRTC. The hub passes the offer to go2rtc
/// and returns its answer, candidates included, so one round trip sets it up;
/// the video then comes straight from go2rtc on the home network.
class WebRtcStreamPlayer extends StreamPlayer {
  WebRtcStreamPlayer(this._hub, this._camera);

  final Hub _hub;
  final String _camera;

  /// Long enough for a slow NVR to start a stream; short enough not to leave
  /// someone staring at a spinner.
  static const _startTimeout = Duration(seconds: 15);

  /// The cameras' sound plays as media, so the volume buttons change media
  /// volume. The plugin's default is a voice call's audio, which the buttons
  /// treat as call volume. Done once, before the first connection: WebRTC
  /// fixes its audio player's settings when it starts.
  static final Future<void> _mediaAudio = () async {
    final media = AndroidAudioConfiguration.media;
    await WebRTC.initialize(
      options: {'androidAudioConfiguration': media.toMap()},
    );
    await Helper.setAndroidAudioConfiguration(media);
  }();

  /// A fresh one per attempt: its first-frame signal comes from the native
  /// side, and isn't promised to fire again for a reused renderer.
  RTCVideoRenderer? _renderer;
  RTCPeerConnection? _pc;
  Timer? _timeout;
  bool _disposed = false;

  StreamState _state = StreamState.connecting;
  String? _error;

  @override
  StreamState get state => _state;

  @override
  String? get error => _error;

  void _set(StreamState state, [String? error]) {
    if (_disposed || (state == _state && error == _error)) return;
    _state = state;
    _error = error;
    notifyListeners();
  }

  void _fail(String message) {
    _timeout?.cancel();
    _set(StreamState.failed, message);
    _closePeer();
  }

  @override
  Future<void> start() async {
    _timeout?.cancel();
    await _closePeer();
    _set(StreamState.connecting);
    try {
      await _mediaAudio;
      final renderer = RTCVideoRenderer();
      await renderer.initialize();
      if (_disposed) {
        await renderer.dispose();
        return;
      }
      _renderer = renderer;
      renderer.onFirstFrameRendered = () {
        if (renderer != _renderer) return;
        _timeout?.cancel();
        _set(StreamState.playing);
      };
      _timeout = Timer(_startTimeout, () => _fail('No video from the camera.'));

      // The home network only: no STUN/TURN servers needed.
      final pc = _pc = await createPeerConnection({
        'sdpSemantics': 'unified-plan',
        'iceServers': <Map<String, dynamic>>[],
      });
      pc.onTrack = (event) {
        if (event.streams.isNotEmpty && _renderer == renderer) {
          renderer.srcObject = event.streams[0];
        }
      };
      pc.onConnectionState = (s) {
        if (s == RTCPeerConnectionState.RTCPeerConnectionStateFailed ||
            s == RTCPeerConnectionState.RTCPeerConnectionStateDisconnected) {
          _fail('Lost the video.');
        }
      };
      await pc.addTransceiver(
        kind: RTCRtpMediaType.RTCRtpMediaTypeVideo,
        init: RTCRtpTransceiverInit(direction: TransceiverDirection.RecvOnly),
      );

      final gathered = Completer<void>();
      pc.onIceGatheringState = (s) {
        if (s == RTCIceGatheringState.RTCIceGatheringStateComplete &&
            !gathered.isCompleted) {
          gathered.complete();
        }
      };
      await pc.setLocalDescription(await pc.createOffer());
      // Send our candidates with the offer: gathering is quick on a LAN, and
      // go2rtc doesn't take trickled ones over this API.
      await gathered.future.timeout(
        const Duration(seconds: 2),
        onTimeout: () {},
      );
      final offer = await pc.getLocalDescription();
      if (_disposed || pc != _pc || offer == null) return;

      final answer = await _hub.answer(_camera, (
        type: offer.type ?? 'offer',
        sdp: offer.sdp ?? '',
      ));
      if (_disposed || pc != _pc) return;
      await pc.setRemoteDescription(
        RTCSessionDescription(answer.sdp, answer.type),
      );
    } on HubException catch (e) {
      _fail(e.message);
    } catch (e) {
      _fail("Couldn't start the video.");
      debugPrint('stream $_camera: $e');
    }
  }

  /// Closes the connection and drops the renderer showing it.
  Future<void> _closePeer() async {
    final pc = _pc;
    final renderer = _renderer;
    _pc = null;
    _renderer = null;
    await pc?.close();
    await renderer?.dispose();
  }

  @override
  Widget buildView() {
    final renderer = _renderer;
    if (renderer == null) return const SizedBox.shrink();
    return RTCVideoView(
      renderer,
      objectFit: RTCVideoViewObjectFit.RTCVideoViewObjectFitContain,
    );
  }

  @override
  void dispose() {
    _disposed = true;
    _timeout?.cancel();
    _closePeer();
    super.dispose();
  }
}
