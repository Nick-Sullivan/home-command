import 'dart:async';

import 'package:flutter/material.dart';

import '../hub/hub.dart';
import '../hub/hub_finder.dart';
import '../hub/pairing_code.dart';
import 'app_settings.dart';

/// The hub at an address, trusted only if its CA has fingerprint `pin`.
typedef HubAt = Hub Function(String address, String pin);

/// The hub this phone is paired with, and pairing. A phone pairs by scanning
/// the code `pair.ps1` shows; pairing again (e.g. after the hub's address
/// changes) replaces the hub it had.
class HubAddressScreen extends StatefulWidget {
  const HubAddressScreen({
    super.key,
    required this.settings,
    required this.hubAt,
    required this.finder,
    required this.scan,
    this.startLink,
    this.onConnected,
  });

  final AppSettings settings;
  final HubAt hubAt;
  final HubFinder finder;

  /// Scans a pairing code; the text, or null if cancelled.
  final Future<String?> Function(BuildContext context) scan;

  /// A pairing link to pair with straight away (debug builds, over adb).
  final String? startLink;

  /// Called once a hub is paired and saved; e.g. to close this screen.
  final VoidCallback? onConnected;

  @override
  State<HubAddressScreen> createState() => _HubAddressScreenState();
}

class _HubAddressScreenState extends State<HubAddressScreen> {
  bool _pairing = false;
  String? _pairError;

  /// Hubs seen on the network: pairing falls back to these when the code's
  /// own addresses don't answer.
  List<FoundHub> _found = const [];
  StreamSubscription<List<FoundHub>>? _finding;

  @override
  void initState() {
    super.initState();
    _finding = widget.finder.find().listen((hubs) => _found = hubs);
    if (PairingCode.parse(widget.startLink ?? '') case final code?) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _pair(code));
    }
  }

  @override
  void dispose() {
    _finding?.cancel();
    super.dispose();
  }

  Future<void> _scan() async {
    final text = await widget.scan(context);
    if (!mounted || text == null) return;
    final code = PairingCode.parse(text);
    if (code == null) {
      setState(() => _pairError = "That isn't a pairing code.");
      return;
    }
    await _pair(code);
  }

  Future<void> _pair(PairingCode code) async {
    if (_pairing) return;
    setState(() {
      _pairing = true;
      _pairError = null;
    });
    final error = await _tryPair(code);
    if (!mounted) return;
    setState(() {
      _pairing = false;
      _pairError = error;
    });
  }

  /// Pairs and saves the hub; the error to show, or null if it worked.
  Future<String?> _tryPair(PairingCode code) async {
    Hub at(String address) => widget.hubAt(address, code.fingerprint);
    final candidates = {
      ...code.addresses,
      for (final h in _found)
        if (h.ca == code.fingerprint) ...h.addresses,
    };
    final address = await reachableAddress(candidates.toList(), at);
    if (address == null) {
      return "Can't reach ${code.hubName}. Is this phone on the same "
          'Wi-Fi?';
    }
    try {
      await at(address).pair(code.code);
    } on HubException catch (e) {
      return e.message;
    }
    // A moment to see it worked, then on to Home.
    if (mounted) setState(() => _pairedWith = code.hubName);
    await Future<void>.delayed(pairedPause);
    // Saved even if the screen was left meanwhile: the hub has paired.
    widget.settings.setPairedHub(
      name: code.hubName,
      address: address,
      pin: code.fingerprint,
    );
    if (mounted) widget.onConnected?.call();
    return null;
  }

  /// How long "Paired with …" shows before Home.
  static const pairedPause = Duration(milliseconds: 1600);

  /// The hub just paired with, while that shows.
  String? _pairedWith;

  @override
  Widget build(BuildContext context) {
    if (_pairedWith case final hub?) {
      return Scaffold(body: _PairedTick(hub: hub));
    }
    final settings = widget.settings;
    final error = switch (_pairError) {
      final error? => Text(
        error,
        key: const ValueKey('pair-error'),
        style: TextStyle(color: Theme.of(context).colorScheme.error),
      ),
      null => null,
    };
    return Scaffold(
      appBar: AppBar(title: const Text('Hub')),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: [
          if (settings.hasHub) ...[
            ListTile(
              key: const ValueKey('paired-hub'),
              contentPadding: EdgeInsets.zero,
              leading: const Icon(Icons.hub_outlined),
              title: Text(settings.hubName ?? 'Hub'),
              subtitle: Text(settings.hubAddress!),
            ),
            const SizedBox(height: 16),
          ] else ...[
            // The phone can't know where the code comes from.
            const Text(
              'Run pair.ps1 on your computer, then scan the code it shows.',
            ),
            const SizedBox(height: 16),
          ],
          Align(
            alignment: Alignment.centerLeft,
            child: FilledButton.icon(
              key: const ValueKey('scan'),
              onPressed: _pairing ? null : _scan,
              icon: _pairing
                  ? const SizedBox.square(
                      dimension: 18,
                      child: CircularProgressIndicator(strokeWidth: 2),
                    )
                  : const Icon(Icons.qr_code_scanner),
              label: const Text('Scan pairing code'),
            ),
          ),
          if (error != null) ...[const SizedBox(height: 12), error],
        ],
      ),
    );
  }
}

/// A tick that pops in, then "Paired with [hub]" fading in under it.
class _PairedTick extends StatelessWidget {
  const _PairedTick({required this.hub});

  final String hub;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Center(
      key: const ValueKey('paired'),
      child: TweenAnimationBuilder<double>(
        tween: Tween(begin: 0, end: 1),
        duration: const Duration(milliseconds: 700),
        builder: (context, t, _) => Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Transform.scale(
              scale: Curves.elasticOut.transform(t),
              child: Container(
                width: 96,
                height: 96,
                decoration: BoxDecoration(
                  color: scheme.primary,
                  shape: BoxShape.circle,
                ),
                child: Icon(Icons.check, size: 56, color: scheme.onPrimary),
              ),
            ),
            const SizedBox(height: 24),
            Opacity(
              opacity: Curves.easeIn.transform((t * 2 - 1).clamp(0.0, 1.0)),
              child: Text(
                'Paired with $hub',
                style: Theme.of(context).textTheme.titleLarge,
              ),
            ),
          ],
        ),
      ),
    );
  }
}
