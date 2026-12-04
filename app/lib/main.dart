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

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Home Command',
      debugShowCheckedModeBanner: false,
      // Dark, like the camera views it mostly shows.
      themeMode: ThemeMode.dark,
      darkTheme: ThemeData(
        colorScheme: ColorScheme.fromSeed(
          seedColor: Colors.teal,
          brightness: Brightness.dark,
        ),
      ),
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
