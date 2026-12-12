import 'package:flutter/material.dart';
import 'package:mobile_scanner/mobile_scanner.dart';

import '../hub/pairing_code.dart';

/// Scans until it sees a pairing code, then closes with its text.
Future<String?> scanPairingCode(BuildContext context) => Navigator.of(
  context,
).push<String>(MaterialPageRoute(builder: (_) => const _PairingScanner()));

class _PairingScanner extends StatefulWidget {
  const _PairingScanner();

  @override
  State<_PairingScanner> createState() => _PairingScannerState();
}

class _PairingScannerState extends State<_PairingScanner> {
  final _controller = MobileScannerController(formats: [BarcodeFormat.qrCode]);
  bool _done = false;

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  void _onDetect(BarcodeCapture capture) {
    if (_done) return;
    for (final barcode in capture.barcodes) {
      final text = barcode.rawValue;
      // Other QR codes are ignored: keep looking.
      if (text != null && PairingCode.parse(text) != null) {
        _done = true;
        Navigator.of(context).pop(text);
        return;
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Scan pairing code')),
      body: MobileScanner(controller: _controller, onDetect: _onDetect),
    );
  }
}
