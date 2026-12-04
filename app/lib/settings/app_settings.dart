import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Choices that outlast a session. Every change is saved straight away.
class AppSettings extends ChangeNotifier {
  AppSettings(this._prefs);

  static const _hubAddressKey = 'hubAddress';

  final SharedPreferences _prefs;

  static Future<AppSettings> open() async =>
      AppSettings(await SharedPreferences.getInstance());

  /// Where the hub is, as `host:port`; null until it's been set.
  String? get hubAddress => _prefs.getString(_hubAddressKey);

  void setHubAddress(String address) {
    final trimmed = address.trim();
    if (trimmed.isEmpty || trimmed == hubAddress) return;
    _prefs.setString(_hubAddressKey, trimmed);
    notifyListeners();
  }
}
