import 'package:flutter/services.dart';
import 'package:http/http.dart' as http;

import 'hub.dart';

/// The phone's key in the Android Keystore, and the certificate the hub
/// signed for it. Abstract so tests can stand in for the Keystore.
abstract interface class PhoneKey {
  /// DER SubjectPublicKeyInfo; the key is made the first time it's asked.
  Future<Uint8List> publicKey();

  /// An ECDSA (SHA-256, ASN.1 DER) signature of [message].
  Future<Uint8List> sign(Uint8List message);

  /// Keeps [certificate], signed by the hub CA [ca], whose fingerprint must
  /// be [pin].
  Future<void> store({
    required Uint8List certificate,
    required Uint8List ca,
    required String pin,
  });
}

/// The Kotlin side: `android/app/src/main/kotlin/.../HubTls.kt`.
const _channel = MethodChannel('homecommand/hub_tls');

class KeystorePhoneKey implements PhoneKey {
  const KeystorePhoneKey();

  @override
  Future<Uint8List> publicKey() async =>
      (await _channel.invokeMethod<Uint8List>('publicKey'))!;

  @override
  Future<Uint8List> sign(Uint8List message) async =>
      (await _channel.invokeMethod<Uint8List>('sign', {'message': message}))!;

  @override
  Future<void> store({
    required Uint8List certificate,
    required Uint8List ca,
    required String pin,
  }) async {
    try {
      await _channel.invokeMethod<void>('store', {
        'certificate': certificate,
        'ca': ca,
        'pin': pin,
      });
    } on PlatformException catch (e) {
      throw _hubException(e);
    }
  }
}

/// The link the app was started with, once; for pairing the emulator over
/// adb (`am start -d`), as it has no camera to scan with.
Future<String?> takeStartLink() =>
    _channel.invokeMethod<String>('takeStartLink');

HubException _hubException(PlatformException e) => switch (e.code) {
  'wrong_hub' => const HubException(
    "That isn't the hub this phone is paired with.",
  ),
  _ => HubException('Something went wrong on the phone: ${e.message}'),
};

/// HTTPS to the hub through the Keystore: the hub must chain to the CA
/// with fingerprint [pin], and the phone shows its certificate once
/// paired. Only `https://` URLs.
class KeystoreHttpClient extends http.BaseClient {
  KeystoreHttpClient(this.pin);

  final String pin;

  /// The Kotlin side's own read timeout, above the app's longest wait (a
  /// garage door move) so the app's timeouts decide.
  static const _readTimeout = Duration(seconds: 75);

  @override
  Future<http.StreamedResponse> send(http.BaseRequest request) async {
    final body = await request.finalize().toBytes();
    final Map<Object?, Object?> reply;
    try {
      reply = (await _channel.invokeMapMethod<Object?, Object?>('request', {
        'url': request.url.toString(),
        'method': request.method,
        'headers': request.headers,
        'body': body,
        'pin': pin,
        'timeoutMs': _readTimeout.inMilliseconds,
      }))!;
    } on PlatformException catch (e) {
      if (e.code == 'unreachable') {
        throw http.ClientException(e.message ?? e.code, request.url);
      }
      throw _hubException(e);
    }
    final bytes = reply['body'] as Uint8List;
    return http.StreamedResponse(
      Stream.value(bytes),
      reply['status'] as int,
      contentLength: bytes.length,
      request: request,
    );
  }
}
