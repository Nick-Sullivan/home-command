import 'package:flutter_webrtc/flutter_webrtc.dart';

/// How the video's connection was made, from WebRTC's stats: the chosen
/// candidate pair's local and remote candidate types and protocol, such as
/// `srflx -> host (udp)`. host is a LAN address, srflx a router's public
/// address learnt from STUN, prflx one learnt during checks, relay a TURN
/// server. Null if the stats have no chosen pair yet.
String? chosenPair(List<StatsReport> stats) {
  final byId = {for (final r in stats) r.id: r};

  // The transport names the pair in use; older stats only mark it nominated.
  String? pairId;
  for (final r in stats) {
    if (r.type == 'transport' && r.values['selectedCandidatePairId'] != null) {
      pairId = '${r.values['selectedCandidatePairId']}';
    }
  }
  pairId ??= stats
      .where(
        (r) =>
            r.type == 'candidate-pair' &&
            r.values['state'] == 'succeeded' &&
            r.values['nominated'] == true,
      )
      .map((r) => r.id)
      .firstOrNull;
  final pair = byId[pairId];
  if (pair == null) return null;

  final local = byId[pair.values['localCandidateId']];
  final remote = byId[pair.values['remoteCandidateId']];
  if (local == null || remote == null) return null;
  return '${local.values['candidateType']} -> '
      '${remote.values['candidateType']} (${local.values['protocol']})';
}

/// The candidate types an SDP offers, such as `host, srflx`, for when the
/// video doesn't connect: what each side could have used.
String candidateTypes(String sdp) {
  final types = RegExp(
    r'^a=candidate:.* typ (\w+)',
    multiLine: true,
  ).allMatches(sdp).map((m) => m.group(1)!).toSet();
  return types.isEmpty ? 'none' : types.join(', ');
}
