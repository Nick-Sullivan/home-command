import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

/// The Home screens a launcher shortcut can open (res/xml/shortcuts.xml),
/// by the same names as their Home tiles' keys.
enum HomeShortcut {
  cameras('cameras'),
  garageDoor('garage-door'),
  lights('lights');

  const HomeShortcut(this.id);

  final String id;

  static HomeShortcut? byId(String? id) =>
      values.where((s) => s.id == id).firstOrNull;
}

/// The screen a launcher shortcut last asked for, until Home [take]s it.
/// Only opens a screen; it never moves anything.
class LaunchShortcuts extends ChangeNotifier {
  HomeShortcut? _pending;

  /// Asks for [shortcut]'s screen.
  void open(HomeShortcut shortcut) {
    _pending = shortcut;
    notifyListeners();
  }

  /// The screen asked for, once.
  HomeShortcut? take() {
    final pending = _pending;
    _pending = null;
    return pending;
  }
}

const _channel = MethodChannel('homecommand/shortcuts');

/// Shortcuts as `ShortcutChannel.kt` passes them: the one the app started
/// with, or else [startScreen] (the setting), then each tapped while it's
/// open.
Future<LaunchShortcuts> launchShortcuts({HomeShortcut? startScreen}) async {
  final shortcuts = LaunchShortcuts();
  _channel.setMethodCallHandler((call) async {
    if (call.method != 'open') return;
    if (HomeShortcut.byId(call.arguments as String?) case final s?) {
      shortcuts.open(s);
    }
  });
  final started =
      HomeShortcut.byId(await _channel.invokeMethod<String>('take')) ??
      startScreen;
  if (started != null) shortcuts.open(started);
  return shortcuts;
}
