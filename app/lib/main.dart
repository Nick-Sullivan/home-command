import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'home/home_screen.dart';
import 'home/launch_shortcuts.dart';
import 'home/loading_house.dart';
import 'hub/hub_finder.dart';
import 'hub/hub_tls.dart';
import 'hub/routed_hub.dart';
import 'settings/app_settings.dart';
import 'settings/hub_address.dart';
import 'settings/pairing_scanner.dart';
import 'vacuum/roborock_app.dart';
import 'video/stream_player.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  // Behind the system bars, as Android 15 and later always do: the launch
  // screen's picture is centred on the whole screen, and LoadingHouse has to
  // match.
  SystemChrome.setEnabledSystemUIMode(SystemUiMode.edgeToEdge);
  final settings = await AppSettings.open();
  // The emulator has no camera to scan with, so debug builds also pair
  // from a link: adb shell am start -S
  // -n com.nicksullivan.home_command.dev/com.homecommand.app.MainActivity
  // -d '<the link hub pair prints>'.
  final startLink = kDebugMode ? await takeStartLink() : null;
  final network = networkChanges();
  final shortcuts = await launchShortcuts(startScreen: settings.startScreen);
  // One per hub: the screens ask again on every settings change, and each
  // one listens for network changes.
  (String, String, RoutedHub)? last;
  await LoadingHouse.precache();
  runApp(
    MyApp(
      settings: settings,
      // At home straight to the hub, away through its relay.
      hubAt: (address, pin) {
        if (last case (
          final a,
          final p,
          final hub,
        ) when a == address && p == pin) {
          return hub;
        }
        final hub = RoutedHub(
          address: address,
          pin: pin,
          settings: settings,
          relay: const KeystoreRelay(),
          networkChanges: network,
        );
        last = (address, pin, hub);
        return hub;
      },
      playerFor: WebRtcStreamPlayer.new,
      finder: BonsoirHubFinder(),
      scan: scanPairingCode,
      shortcuts: shortcuts,
      openRoborock: openRoborockApp,
      startLink: startLink,
    ),
  );
}

class MyApp extends StatelessWidget {
  const MyApp({
    super.key,
    required this.settings,
    required this.hubAt,
    required this.playerFor,
    required this.finder,
    required this.scan,
    required this.shortcuts,
    required this.openRoborock,
    this.startLink,
  });

  final AppSettings settings;

  /// The hub at an address; swapped for a fake in tests.
  final HubAt hubAt;
  final StreamPlayerFactory playerFor;

  /// Finds hubs on the network; swapped for a fake in tests.
  final HubFinder finder;

  /// Scans a pairing code with the camera; swapped for a fake in tests.
  final Future<String?> Function(BuildContext context) scan;

  /// Screens the launcher's shortcuts ask for; driven directly in tests.
  final LaunchShortcuts shortcuts;

  /// Opens the Roborock app, on the vacuum with that ID if there is one, or
  /// false if it isn't installed; swapped for a fake in tests.
  final Future<bool> Function(String? duid) openRoborock;

  /// A pairing link the app was started with (debug builds).
  final String? startLink;

  /// "Dusk", from the icon (tool/app_icon/house.py): its sky, darkened, for
  /// surfaces, its roof for what you press, and its garage light.
  static final duskScheme =
      ColorScheme.fromSeed(
        seedColor: const Color(0xFF5F489C),
        brightness: Brightness.dark,
      ).copyWith(
        primary: const Color(0xFFF26A5E),
        onPrimary: const Color(0xFF1D1030),
        primaryContainer: const Color(0xFF8F2850),
        onPrimaryContainer: const Color(0xFFFFE6C4),
        secondary: const Color(0xFFB9A3E0),
        onSecondary: const Color(0xFF1D1030),
        secondaryContainer: const Color(0xFF4A3A7A),
        onSecondaryContainer: const Color(0xFFEDE4FA),
        tertiary: const Color(0xFFFFD873),
        onTertiary: const Color(0xFF1D1030),
        surface: const Color(0xFF1E1732),
        onSurface: const Color(0xFFF5ECE4),
        onSurfaceVariant: const Color(0xFFC9BDDB),
        outline: const Color(0xFF9184AB),
        outlineVariant: const Color(0xFF4A3F66),
        surfaceContainerLowest: const Color(0xFF181228),
        surfaceContainerLow: const Color(0xFF251D3D),
        surfaceContainer: const Color(0xFF2B2247),
        surfaceContainerHigh: const Color(0xFF30264E),
        surfaceContainerHighest: const Color(0xFF3C3160),
      );

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      // The name in the recent apps; the launcher's is appLabel in
      // android/app/build.gradle.kts. Debug builds also get Flutter's banner.
      title: kDebugMode ? 'dbg: Home Command' : 'Home Command',
      // Dark, like the camera views it mostly shows.
      themeMode: ThemeMode.dark,
      darkTheme: ThemeData(colorScheme: duskScheme),
      home: ListenableBuilder(
        listenable: settings,
        builder: (context, _) {
          final address = settings.hubAddress;
          final pin = settings.hubPin;
          // A hub saved before pairing existed must pair too.
          if (address == null || pin == null) {
            return HubAddressScreen(
              settings: settings,
              hubAt: hubAt,
              finder: finder,
              scan: scan,
              startLink: startLink,
            );
          }
          return HomeScreen(
            // A new hub whenever the address or the hub changes.
            key: ValueKey((address, pin)),
            hub: hubAt(address, pin),
            playerFor: playerFor,
            shortcuts: shortcuts,
            openRoborock: openRoborock,
            onOpenSettings: () => _openSettings(context),
          );
        },
      ),
    );
  }

  void _openSettings(BuildContext context) {
    final navigator = Navigator.of(context);
    navigator.push(
      MaterialPageRoute<void>(
        builder: (_) => HubAddressScreen(
          settings: settings,
          hubAt: hubAt,
          finder: finder,
          scan: scan,
          isSettings: true,
          onConnected: navigator.pop,
        ),
      ),
    );
  }
}
