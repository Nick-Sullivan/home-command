import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_webrtc/flutter_webrtc.dart';

import '../hub/hub.dart';
import 'ice_log.dart';

enum StreamState { connecting, playing, failed }

/// Live video of one camera. Abstract so widget tests can stand in for
/// WebRTC, which needs a real device.
abstract class StreamPlayer extends ChangeNotifier {
  StreamState get state;

  /// Why it failed, fit to show; set when [state] is failed.
  String? get error;

  /// Starts (or, after a failure, restarts) the stream.
  Future<void> start();

  /// Disconnects until the next [start]; connecting meanwhile.
  void stop();

  /// The video itself; only meaningful while [state] is playing.
  Widget buildView();
}

typedef StreamPlayerFactory = StreamPlayer Function(Hub hub, String camera);

/// Receives a camera's video (no sound) over WebRTC. The hub passes the offer
/// to go2rtc and returns its answer, candidates included, so one round trip
/// sets it up; the video then comes straight from go2rtc on the home network.
class WebRtcStreamPlayer extends StreamPlayer {
  WebRtcStreamPlayer(this._hub, this._camera);

  final Hub _hub;
  final String _camera;

  /// Long enough for a slow NVR to start a stream; short enough not to leave
  /// someone staring at a spinner.
  static const _startTimeout = Duration(seconds: 15);

  /// A fresh one per attempt: its first-frame signal comes from the native
  /// side, and isn't promised to fire again for a reused renderer.
  RTCVideoRenderer? _renderer;
  RTCPeerConnection? _pc;
  Timer? _timeout;

  /// Goes up with every start, stop and failure, so an attempt can tell it's
  /// over.
  int _attempt = 0;
  bool _disposed = false;

  /// Candidate types in this attempt's offer and answer, for the log.
  String? _offered;
  String? _answered;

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
    _attempt++;
    _timeout?.cancel();
    _set(StreamState.failed, message);
    _closePeer();
  }

  @override
  void stop() {
    _attempt++;
    _timeout?.cancel();
    _closePeer();
    _set(StreamState.connecting);
  }

  @override
  Future<void> start() async {
    final attempt = ++_attempt;
    bool over() => _disposed || attempt != _attempt;
    _timeout?.cancel();
    await _closePeer();
    if (over()) return;
    _offered = _answered = null;
    _set(StreamState.connecting);
    try {
      final renderer = RTCVideoRenderer();
      await renderer.initialize();
      if (over()) {
        await renderer.dispose();
        return;
      }
      _renderer = renderer;
      renderer.onFirstFrameRendered = () {
        if (renderer != _renderer) return;
        _timeout?.cancel();
        _set(StreamState.playing);
      };
      _timeout = Timer(_startTimeout, () {
        // What each side offered: with no pair in common, these say
        // whether a TURN server would have helped.
        debugPrint(
          'stream $_camera: no video; phone offered ${_offered ?? 'nothing'}, '
          'go2rtc ${_answered ?? 'no answer'}',
        );
        _fail('No video from the camera.');
      });

      // STUN for away from home: the phone learns its public address, as
      // go2rtc does its own (config/go2rtc.yaml), so the two can reach
      // each other through their routers. At home the LAN address wins.
      final pc = await createPeerConnection({
        'sdpSemantics': 'unified-plan',
        'iceServers': [
          {'urls': 'stun:stun.l.google.com:19302'},
        ],
      });
      if (over()) {
        await pc.close();
        return;
      }
      _pc = pc;
      pc.onTrack = (event) {
        if (event.streams.isNotEmpty && _renderer == renderer) {
          renderer.srcObject = event.streams[0];
        }
      };
      pc.onConnectionState = (s) {
        if (over()) return;
        if (s == RTCPeerConnectionState.RTCPeerConnectionStateConnected) {
          _logPair(pc);
        }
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
      // Empty constraints, not the plugin's default, which asks for audio
      // too. Without an audio track the phone stays out of call mode (the
      // plugin switches to it for any audio, taking over the volume keys).
      await pc.setLocalDescription(await pc.createOffer({}));
      // Send our candidates with the offer (go2rtc doesn't take trickled
      // ones over this API): a STUN answer takes well under this.
      await gathered.future.timeout(
        const Duration(seconds: 2),
        onTimeout: () {},
      );
      final offer = await pc.getLocalDescription();
      if (over() || offer == null) return;
      _offered = candidateTypes(offer.sdp ?? '');

      final answer = await _hub.answer(_camera, (
        type: offer.type ?? 'offer',
        sdp: offer.sdp ?? '',
      ));
      if (over()) return;
      _answered = candidateTypes(answer.sdp);
      await pc.setRemoteDescription(
        RTCSessionDescription(answer.sdp, answer.type),
      );
    } on HubException catch (e) {
      if (over()) return;
      _fail(e.message);
    } catch (e) {
      if (over()) return;
      _fail("Couldn't start the video.");
      debugPrint('stream $_camera: $e');
    }
  }

  /// Logs how the video connected (see [chosenPair]): the data for deciding
  /// on a TURN server.
  Future<void> _logPair(RTCPeerConnection pc) async {
    try {
      final pair = chosenPair(await pc.getStats());
      debugPrint('stream $_camera: connected ${pair ?? '(pair unknown)'}');
    } catch (e) {
      debugPrint('stream $_camera: no stats: $e');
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
