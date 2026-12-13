import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../home/launch_shortcuts.dart';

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
  /// A different hub forgets the old one's relay.
  void setPairedHub({
    required String name,
    required String address,
    required String pin,
  }) {
    if (name == hubName && address == hubAddress && pin == hubPin) return;
    if (pin != hubPin) {
      _prefs.remove(_hubIdKey);
      _prefs.remove(_relayKey);
    }
    _prefs.setString(_hubNameKey, name);
    _prefs.setString(_hubAddressKey, address);
    _prefs.setString(_hubPinKey, pin);
    notifyListeners();
  }

  static const _startScreenKey = 'startScreen';

  /// The screen the app opens to over Home, by its [HomeShortcut.id];
  /// null for Home itself.
  HomeShortcut? get startScreen =>
      HomeShortcut.byId(_prefs.getString(_startScreenKey));

  set startScreen(HomeShortcut? screen) {
    if (screen == startScreen) return;
    if (screen == null) {
      _prefs.remove(_startScreenKey);
    } else {
      _prefs.setString(_startScreenKey, screen.id);
    }
    notifyListeners();
  }

  static const _hubIdKey = 'hubId';
  static const _relayKey = 'hubRelay';

  /// How to reach the paired hub away from home: its relay id and the relay
  /// (an AWS IoT endpoint). Null until the app has asked the hub at home,
  /// or if the hub has no relay.
  ({String hubId, String endpoint})? get relay {
    final id = _prefs.getString(_hubIdKey);
    final endpoint = _prefs.getString(_relayKey);
    if (id == null || endpoint == null) return null;
    return (hubId: id, endpoint: endpoint);
  }

  /// What the hub said at home (`GET /api/hub`). Doesn't notify: nothing on
  /// screen shows it, and a rebuild would make a new hub.
  void setRelay({required String hubId, required String? endpoint}) {
    _prefs.setString(_hubIdKey, hubId);
    if (endpoint == null) {
      _prefs.remove(_relayKey);
    } else {
      _prefs.setString(_relayKey, endpoint);
    }
  }
}
