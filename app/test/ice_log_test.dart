import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_webrtc/flutter_webrtc.dart';
import 'package:home_command/video/ice_log.dart';

StatsReport report(String id, String type, Map<String, dynamic> values) =>
    StatsReport(id, type, 0, values);

final candidates = [
  report('L1', 'local-candidate', {'candidateType': 'host', 'protocol': 'udp'}),
  report('L2', 'local-candidate', {
    'candidateType': 'srflx',
    'protocol': 'udp',
  }),
  report('R1', 'remote-candidate', {
    'candidateType': 'host',
    'protocol': 'udp',
  }),
  report('R2', 'remote-candidate', {
    'candidateType': 'srflx',
    'protocol': 'udp',
  }),
];

void main() {
  test('the transport names the pair in use', () {
    final stats = [
      ...candidates,
      report('P1', 'candidate-pair', {
        'localCandidateId': 'L1',
        'remoteCandidateId': 'R1',
        'state': 'failed',
        'nominated': false,
      }),
      report('P2', 'candidate-pair', {
        'localCandidateId': 'L2',
        'remoteCandidateId': 'R2',
        'state': 'succeeded',
        'nominated': true,
      }),
      report('T', 'transport', {'selectedCandidatePairId': 'P2'}),
    ];
    expect(chosenPair(stats), 'srflx -> srflx (udp)');
  });

  test('without a transport, the nominated pair that succeeded', () {
    final stats = [
      ...candidates,
      report('P1', 'candidate-pair', {
        'localCandidateId': 'L1',
        'remoteCandidateId': 'R1',
        'state': 'succeeded',
        'nominated': true,
      }),
    ];
    expect(chosenPair(stats), 'host -> host (udp)');
  });

  test('no pair chosen yet', () {
    expect(chosenPair(candidates), isNull);
  });

  test('candidate types in an SDP', () {
    const sdp =
        'v=0\r\n'
        'a=candidate:1 1 udp 2122260223 192.168.1.5 50000 typ host generation 0\r\n'
        'a=candidate:2 1 udp 1686052607 203.0.113.9 50000 typ srflx raddr 192.168.1.5 rport 50000\r\n'
        'a=candidate:3 1 tcp 1518280447 192.168.1.5 9 typ host tcptype active\r\n';
    expect(candidateTypes(sdp), 'host, srflx');
    expect(candidateTypes('v=0\r\n'), 'none');
  });
}
