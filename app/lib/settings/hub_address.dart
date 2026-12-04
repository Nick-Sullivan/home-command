import 'dart:async';

import 'package:flutter/material.dart';

import '../hub/hub.dart';
import '../hub/hub_finder.dart';
import 'app_settings.dart';

/// Where the hub is chosen: hubs found on the network are listed, or an
/// address can be typed. Either way, Connect checks the hub answers before
/// keeping the address.
class HubAddressScreen extends StatefulWidget {
  const HubAddressScreen({
    super.key,
    required this.settings,
    required this.hubAt,
    required this.finder,
    this.onConnected,
  });

  final AppSettings settings;
  final Hub Function(String address) hubAt;
  final HubFinder finder;

  /// Called once the address is saved; e.g. to close this screen.
  final VoidCallback? onConnected;

  @override
  State<HubAddressScreen> createState() => _HubAddressScreenState();
}

class _HubAddressScreenState extends State<HubAddressScreen> {
  late final _address = TextEditingController(
    text: widget.settings.hubAddress ?? '',
  );
  bool _connecting = false;
  String? _error;

  /// Found hubs that answered, by name, with the address that answered.
  final _reachable = <String, String>{};
  StreamSubscription<List<FoundHub>>? _finding;

  /// The bar under the app bar shows until a hub turns up, or for a while.
  bool _searching = true;
  Timer? _searchTimeout;

  @override
  void initState() {
    super.initState();
    _finding = widget.finder.find().listen(_onFound);
    _searchTimeout = Timer(const Duration(seconds: 10), () {
      if (mounted) setState(() => _searching = false);
    });
  }

  @override
  void dispose() {
    _finding?.cancel();
    _searchTimeout?.cancel();
    _address.dispose();
    super.dispose();
  }

  Future<void> _onFound(List<FoundHub> hubs) async {
    final names = {for (final h in hubs) h.name};
    setState(() => _reachable.removeWhere((name, _) => !names.contains(name)));
    for (final hub in hubs) {
      final address = await reachableAddress(hub, widget.hubAt);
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
    if (address.isEmpty || _connecting) return;
    setState(() {
      _connecting = true;
      _error = null;
    });
    try {
      await widget.hubAt(address).cameras();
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

  @override
  Widget build(BuildContext context) {
    final saved = widget.settings.hubAddress;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Hub'),
        bottom: _searching
            ? const PreferredSize(
                preferredSize: Size.fromHeight(4),
                child: LinearProgressIndicator(key: ValueKey('searching')),
              )
            : null,
      ),
      body: ListView(
        padding: const EdgeInsets.symmetric(vertical: 8),
        children: [
          for (final MapEntry(key: name, value: address) in _reachable.entries)
            ListTile(
              key: ValueKey(('found-hub', name)),
              leading: const Icon(Icons.hub_outlined),
              title: Text(name),
              subtitle: Text(address),
              trailing: address == saved ? const Icon(Icons.check) : null,
              enabled: !_connecting,
              onTap: () => _choose(address),
            ),
          Padding(
            padding: const EdgeInsets.all(16),
            child: TextField(
              key: const ValueKey('hub-address'),
              controller: _address,
              keyboardType: TextInputType.url,
              autocorrect: false,
              enabled: !_connecting,
              decoration: InputDecoration(
                labelText: 'Hub address',
                // The form isn't guessable: host and port.
                hintText: '192.168.1.10:8080',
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
                onPressed: _connecting ? null : _connect,
                child: _connecting
                    ? const SizedBox.square(
                        dimension: 18,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : const Text('Connect'),
              ),
            ),
          ),
        ],
      ),
    );
  }
}
