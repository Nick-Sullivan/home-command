import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Choices that outlast a session. Every change is saved straight away.
class AppSettings extends ChangeNotifier {
  AppSettings(this._prefs);

  static const _hubAddressKey = 'hubAddress';
  static const _hubPinKey = 'hubPin';

  final SharedPreferences _prefs;

  static Future<AppSettings> open() async =>
      AppSettings(await SharedPreferences.getInstance());

  /// Where the hub is, as `host:port`; null until it's been set.
  String? get hubAddress => _prefs.getString(_hubAddressKey);

  /// Fingerprint of the paired hub's CA; null until the phone has paired.
  String? get hubPin => _prefs.getString(_hubPinKey);

  /// Whether there's a paired hub to talk to.
  bool get hasHub => hubAddress != null && hubPin != null;

  void setHubAddress(String address) {
    final trimmed = address.trim();
    if (trimmed.isEmpty || trimmed == hubAddress) return;
    _prefs.setString(_hubAddressKey, trimmed);
    notifyListeners();
  }

  /// After pairing: the hub at [address], whose CA is [pin].
  void setPairedHub({required String address, required String pin}) {
    if (address == hubAddress && pin == hubPin) return;
    _prefs.setString(_hubAddressKey, address);
    _prefs.setString(_hubPinKey, pin);
    notifyListeners();
  }
}
