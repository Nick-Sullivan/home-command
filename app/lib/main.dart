import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';

import 'home/home_screen.dart';
import 'home/launch_shortcuts.dart';
import 'hub/hub_finder.dart';
import 'hub/hub_tls.dart';
import 'hub/routed_hub.dart';
import 'settings/app_settings.dart';
import 'settings/hub_address.dart';
import 'settings/pairing_scanner.dart';
import 'video/stream_player.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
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

  /// A pairing link the app was started with (debug builds).
  final String? startLink;

  /// "Dusk", the launcher icon's colours: charcoal surfaces, an off-white
  /// like the dish, and terracotta like its signal.
  static final duskScheme =
      ColorScheme.fromSeed(
        seedColor: const Color(0xFFD6926F),
        brightness: Brightness.dark,
      ).copyWith(
        primary: const Color(0xFFD6926F),
        onPrimary: const Color(0xFF2E313A),
        surface: const Color(0xFF24272F),
        onSurface: const Color(0xFFEBE7DF),
        surfaceContainerLowest: const Color(0xFF1F2228),
        surfaceContainerLow: const Color(0xFF292C34),
        surfaceContainer: const Color(0xFF2E313A),
        surfaceContainerHigh: const Color(0xFF33363F),
        surfaceContainerHighest: const Color(0xFF393D47),
      );

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Home Command',
      debugShowCheckedModeBanner: false,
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
