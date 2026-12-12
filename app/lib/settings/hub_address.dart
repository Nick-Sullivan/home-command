import 'dart:async';

import 'package:flutter/material.dart';

import '../hub/hub.dart';
import '../hub/hub_finder.dart';
import '../hub/pairing_code.dart';
import 'app_settings.dart';

/// The hub at an address, trusted only if its CA has fingerprint `pin`.
typedef HubAt = Hub Function(String address, String pin);

/// Where the hub is chosen. A phone first pairs by scanning the code
/// `pair.ps1` shows. Once paired, its hub is listed when found on the
/// network, or its address can be typed; either way, Connect checks the hub
/// answers before keeping the address.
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

  /// Called once the address is saved; e.g. to close this screen.
  final VoidCallback? onConnected;

  @override
  State<HubAddressScreen> createState() => _HubAddressScreenState();
}

class _HubAddressScreenState extends State<HubAddressScreen> {
  late final _address = TextEditingController(
    text: widget.settings.hasHub ? widget.settings.hubAddress : '',
  );
  bool _connecting = false;
  bool _pairing = false;
  bool get _busy => _connecting || _pairing;
  String? _error;
  String? _pairError;

  /// Everything seen on the network, paired or not: pairing falls back to
  /// these when the code's own addresses don't answer.
  List<FoundHub> _found = const [];

  /// The paired hub when found, by name, with the address that answered.
  final _reachable = <String, String>{};
  StreamSubscription<List<FoundHub>>? _finding;

  /// The bar under the app bar shows until the hub turns up, or for a
  /// while.
  bool _searching = true;
  Timer? _searchTimeout;

  @override
  void initState() {
    super.initState();
    _finding = widget.finder.find().listen(_onFound);
    _searchTimeout = Timer(const Duration(seconds: 10), () {
      if (mounted) setState(() => _searching = false);
    });
    if (PairingCode.parse(widget.startLink ?? '') case final code?) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _pair(code));
    }
  }

  @override
  void dispose() {
    _finding?.cancel();
    _searchTimeout?.cancel();
    _address.dispose();
    super.dispose();
  }

  Future<void> _onFound(List<FoundHub> hubs) async {
    _found = hubs;
    final pin = widget.settings.hubPin;
    final ours = [
      for (final h in hubs)
        if (pin != null && h.ca == pin) h,
    ];
    final names = {for (final h in ours) h.name};
    setState(() => _reachable.removeWhere((name, _) => !names.contains(name)));
    for (final hub in ours) {
      final address = await reachableAddress(
        hub.addresses,
        (address) => widget.hubAt(address, pin!),
      );
      if (!mounted) return;
      setState(() {
        if (address == null) {
          _reachable.remove(hub.name);
        } else {
          _reachable[hub.name] = address;
          _searching = false;
        }
      });
    }
  }

  Future<void> _connect() async {
    final address = _address.text.trim();
    final pin = widget.settings.hubPin;
    if (address.isEmpty || _busy || pin == null) return;
    setState(() {
      _connecting = true;
      _error = null;
    });
    try {
      await widget.hubAt(address, pin).cameras();
    } on HubException catch (e) {
      if (mounted) {
        setState(() {
          _connecting = false;
          _error = e.message;
        });
      }
      return;
    }
    if (!mounted) return;
    setState(() => _connecting = false);
    widget.settings.setHubAddress(address);
    widget.onConnected?.call();
  }

  void _choose(String address) {
    _address.text = address;
    _connect();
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
    if (_busy) return;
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
    widget.settings.setPairedHub(address: address, pin: code.fingerprint);
    widget.onConnected?.call();
    return null;
  }

  @override
  Widget build(BuildContext context) {
    final paired = widget.settings.hasHub;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Hub'),
        bottom: paired && _searching
            ? const PreferredSize(
                preferredSize: Size.fromHeight(4),
                child: LinearProgressIndicator(key: ValueKey('searching')),
              )
            : null,
      ),
      body: paired ? _paired(context) : _unpaired(context),
    );
  }

  Widget _scanButton() => FilledButton.icon(
    key: const ValueKey('scan'),
    onPressed: _busy ? null : _scan,
    icon: _pairing
        ? const SizedBox.square(
            dimension: 18,
            child: CircularProgressIndicator(strokeWidth: 2),
          )
        : const Icon(Icons.qr_code_scanner),
    label: const Text('Scan pairing code'),
  );

  Widget? _pairErrorText(BuildContext context) => switch (_pairError) {
    final error? => Text(
      error,
      key: const ValueKey('pair-error'),
      style: TextStyle(color: Theme.of(context).colorScheme.error),
    ),
    null => null,
  };

  Widget _unpaired(BuildContext context) {
    return ListView(
      padding: const EdgeInsets.all(16),
      children: [
        // The phone can't know where the code comes from.
        const Text(
          'Run pair.ps1 on your computer, then scan the code it '
          'shows.',
        ),
        const SizedBox(height: 16),
        Align(alignment: Alignment.centerLeft, child: _scanButton()),
        if (_pairErrorText(context) case final error?) ...[
          const SizedBox(height: 12),
          error,
        ],
      ],
    );
  }

  Widget _paired(BuildContext context) {
    final saved = widget.settings.hubAddress;
    return ListView(
      padding: const EdgeInsets.symmetric(vertical: 8),
      children: [
        for (final MapEntry(key: name, value: address) in _reachable.entries)
          ListTile(
            key: ValueKey(('found-hub', name)),
            leading: const Icon(Icons.hub_outlined),
            title: Text(name),
            subtitle: Text(address),
            trailing: address == saved ? const Icon(Icons.check) : null,
            enabled: !_busy,
            onTap: () => _choose(address),
          ),
        Padding(
          padding: const EdgeInsets.all(16),
          child: TextField(
            key: const ValueKey('hub-address'),
            controller: _address,
            keyboardType: TextInputType.url,
            autocorrect: false,
            enabled: !_busy,
            decoration: InputDecoration(
              labelText: 'Hub address',
              // The form isn't guessable: host and port.
              hintText: '192.168.1.10:8443',
              errorText: _error,
              border: const OutlineInputBorder(),
            ),
            onSubmitted: (_) => _connect(),
          ),
        ),
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: 16),
          child: Align(
            alignment: Alignment.centerRight,
            child: FilledButton(
              onPressed: _busy ? null : _connect,
              child: _connecting
                  ? const SizedBox.square(
                      dimension: 18,
                      child: CircularProgressIndicator(strokeWidth: 2),
                    )
                  : const Text('Connect'),
            ),
          ),
        ),
        const Padding(
          padding: EdgeInsets.symmetric(vertical: 16),
          child: Divider(),
        ),
        // Pairing again, e.g. with a new hub.
        ListTile(
          key: const ValueKey('scan'),
          leading: const Icon(Icons.qr_code_scanner),
          title: const Text('Scan pairing code'),
          trailing: _pairing
              ? const SizedBox.square(
                  dimension: 18,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : null,
          enabled: !_busy,
          onTap: _scan,
        ),
        if (_pairErrorText(context) case final error?)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16),
            child: error,
          ),
      ],
    );
  }
}
