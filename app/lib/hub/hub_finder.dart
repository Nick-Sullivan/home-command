import 'dart:async';

import 'package:bonsoir/bonsoir.dart';
import 'package:flutter/foundation.dart';

import 'hub.dart';

/// A hub advertising itself on the network (see `hub/src/discovery.rs`).
class FoundHub {
  const FoundHub({required this.name, required this.addresses, this.ca});

  /// What the hub calls itself, e.g. the laptop's name.
  final String name;

  /// Where it might be reached, as `host:port`; not yet checked.
  final List<String> addresses;

  /// Fingerprint of its CA, so the paired hub can be told apart; null from
  /// hubs older than pairing.
  final String? ca;

  @override
  bool operator ==(Object other) =>
      other is FoundHub &&
      other.name == name &&
      other.ca == ca &&
      listEquals(other.addresses, addresses);

  @override
  int get hashCode => Object.hash(name, ca, Object.hashAll(addresses));
}

/// Watches the network for hubs. Abstract so tests can stand in for mDNS.
abstract interface class HubFinder {
  /// The hubs seen so far, re-sent whenever one appears or goes. Listening
  /// starts the search; cancelling stops it.
  Stream<List<FoundHub>> find();
}

/// The first of [hub]'s addresses that answers, or null if none does.
/// Advertised addresses can include ones the phone can't reach.
Future<String?> reachableAddress(
  List<String> addresses,
  Hub Function(String address) hubAt,
) async {
  for (final address in addresses) {
    if (await hubAt(address).isUp()) return address;
  }
  return null;
}

/// Finds hubs with Android's network service discovery, via Bonsoir.
class BonsoirHubFinder implements HubFinder {
  static const serviceType = '_homecommand._tcp';

  @override
  Stream<List<FoundHub>> find() {
    late final StreamController<List<FoundHub>> out;
    BonsoirDiscovery? discovery;
    StreamSubscription<BonsoirDiscoveryEvent>? events;
    final found = <String, FoundHub>{};

    void emit() => out.add(found.values.toList());

    Future<void> start() async {
      final d = discovery = BonsoirDiscovery(type: serviceType);
      await d.initialize();
      events = d.eventStream?.listen((event) {
        switch (event) {
          case BonsoirDiscoveryServiceFoundEvent(:final service):
            d.serviceResolver.resolveService(service);
          case BonsoirDiscoveryServiceResolvedEvent(:final service) ||
              BonsoirDiscoveryServiceUpdatedEvent(:final service):
            final host = service.host;
            if (host == null) return;
            found[service.name] = FoundHub(
              name: service.attributes['name'] ?? service.name,
              addresses: ['${_hostForUrl(host)}:${service.port}'],
              ca: service.attributes['ca'],
            );
            emit();
          case BonsoirDiscoveryServiceLostEvent(:final service):
            if (found.remove(service.name) != null) emit();
          default:
        }
      });
      await d.start();
    }

    out = StreamController<List<FoundHub>>(
      onListen: () {
        emit();
        start().catchError((Object e) {
          debugPrint('hub discovery: $e');
        });
      },
      onCancel: () async {
        await events?.cancel();
        await discovery?.stop();
      },
    );
    return out.stream;
  }

  /// IPv6 addresses need brackets in a URL.
  static String _hostForUrl(String host) =>
      host.contains(':') && !host.startsWith('[') ? '[$host]' : host;
}
