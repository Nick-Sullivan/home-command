/// What the QR code from `hub pair` (`hub/src/pairing.rs`) holds:
/// `homecommand://pair?hub=...&ca=...&code=...&addr=...`.
class PairingCode {
  const PairingCode({
    required this.hubName,
    required this.fingerprint,
    required this.code,
    required this.addresses,
  });

  /// What the hub calls itself.
  final String hubName;

  /// Of the hub's CA: the phone trusts only a hub with this CA.
  final String fingerprint;

  /// One-time; the hub signs the phone's key for it.
  final String code;

  /// Where the hub was, as `host:port`; it may also be found over mDNS.
  final List<String> addresses;

  /// The code in [text], or null if it isn't a pairing code.
  static PairingCode? parse(String text) {
    final uri = Uri.tryParse(text.trim());
    if (uri == null || uri.scheme != 'homecommand' || uri.host != 'pair') {
      return null;
    }
    final query = uri.queryParametersAll;
    String? one(String key) => switch (query[key]) {
      [final value] when value.isNotEmpty => value,
      _ => null,
    };
    final fingerprint = one('ca');
    final code = one('code');
    if (fingerprint == null || code == null) return null;
    return PairingCode(
      hubName: one('hub') ?? 'Hub',
      fingerprint: fingerprint,
      code: code,
      addresses: query['addr'] ?? const [],
    );
  }
}
