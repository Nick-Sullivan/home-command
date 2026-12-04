import 'package:flutter/material.dart';

import 'home/home_screen.dart';
import 'hub/http_hub.dart';
import 'hub/hub.dart';
import 'hub/hub_finder.dart';
import 'settings/app_settings.dart';
import 'settings/hub_address.dart';
import 'video/stream_player.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  final settings = await AppSettings.open();
  runApp(
    MyApp(
      settings: settings,
      hubAt: HttpHub.new,
      playerFor: WebRtcStreamPlayer.new,
      finder: BonsoirHubFinder(),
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
  });

  final AppSettings settings;

  /// The hub at an address; swapped for a fake in tests.
  final Hub Function(String address) hubAt;
  final StreamPlayerFactory playerFor;

  /// Finds hubs on the network; swapped for a fake in tests.
  final HubFinder finder;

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
          if (address == null) {
            return HubAddressScreen(
              settings: settings,
              hubAt: hubAt,
              finder: finder,
            );
          }
          return HomeScreen(
            // A new hub whenever the address changes.
            key: ValueKey(address),
            hub: hubAt(address),
            playerFor: playerFor,
            onOpenHubSettings: () => _openHubSettings(context),
          );
        },
      ),
    );
  }

  void _openHubSettings(BuildContext context) {
    final navigator = Navigator.of(context);
    navigator.push(
      MaterialPageRoute<void>(
        builder: (_) => HubAddressScreen(
          settings: settings,
          hubAt: hubAt,
          finder: finder,
          onConnected: navigator.pop,
        ),
      ),
    );
  }
}
