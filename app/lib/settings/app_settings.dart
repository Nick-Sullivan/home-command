import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Choices that outlast a session. Every change is saved straight away.
class AppSettings extends ChangeNotifier {
  AppSettings(this._prefs);

  static const _hubNameKey = 'hubName';
  static const _hubAddressKey = 'hubAddress';
  static const _hubPinKey = 'hubPin';

  final SharedPreferences _prefs;

  static Future<AppSettings> open() async =>
      AppSettings(await SharedPreferences.getInstance());

  /// What the paired hub calls itself; null if paired before names were
  /// kept.
  String? get hubName => _prefs.getString(_hubNameKey);

  /// Where the hub is, as `host:port`; null until paired.
  String? get hubAddress => _prefs.getString(_hubAddressKey);

  /// Fingerprint of the paired hub's CA; null until the phone has paired.
  String? get hubPin => _prefs.getString(_hubPinKey);

  /// Whether there's a paired hub to talk to.
  bool get hasHub => hubAddress != null && hubPin != null;

  /// After pairing: the hub called [name] at [address], whose CA is [pin].
  void setPairedHub({
    required String name,
    required String address,
    required String pin,
  }) {
    if (name == hubName && address == hubAddress && pin == hubPin) return;
    _prefs.setString(_hubNameKey, name);
    _prefs.setString(_hubAddressKey, address);
    _prefs.setString(_hubPinKey, pin);
    notifyListeners();
  }
}
