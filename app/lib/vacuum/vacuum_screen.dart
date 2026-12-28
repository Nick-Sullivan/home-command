import 'package:flutter/material.dart';

import '../hub/hub.dart';
import 'vacuum_controller.dart';

/// The vacuum: what it's doing, its battery, and how the clean is going.
class VacuumScreen extends StatefulWidget {
  const VacuumScreen({
    super.key,
    required this.hub,
    required this.openRoborock,
  });

  final Hub hub;

  /// Opens the Roborock app, on the vacuum with that ID if there is one; false
  /// if it isn't installed.
  final Future<bool> Function(String? duid) openRoborock;

  @override
  State<VacuumScreen> createState() => _VacuumScreenState();
}

class _VacuumScreenState extends State<VacuumScreen> {
  late final _controller = VacuumController(widget.hub);

  @override
  void initState() {
    super.initState();
    _controller.start();
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Vacuum')),
      body: ListenableBuilder(
        listenable: _controller,
        builder: (context, _) => _body(context),
      ),
      // Outside the body: it works without the hub too.
      bottomNavigationBar: SafeArea(
        minimum: const EdgeInsets.all(24),
        child: OutlinedButton.icon(
          onPressed: _openRoborock,
          icon: const Icon(Icons.open_in_new),
          label: const Text('Open Roborock'),
        ),
      ),
    );
  }

  Future<void> _openRoborock() async {
    if (await widget.openRoborock(_controller.vacuum?.duid) || !mounted) return;
    ScaffoldMessenger.of(
      context,
    ).showSnackBar(const SnackBar(content: Text('Roborock not installed')));
  }

  Widget _body(BuildContext context) {
    final vacuum = _controller.vacuum;
    final error = _controller.error;
    if (vacuum == null) {
      if (error == null) {
        return const Center(child: CircularProgressIndicator());
      }
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(error, textAlign: TextAlign.center),
              const SizedBox(height: 16),
              FilledButton.tonal(
                onPressed: _controller.refresh,
                child: const Text('Retry'),
              ),
            ],
          ),
        ),
      );
    }
    return Column(
      children: [
        // Polling failed: the state below is as last seen.
        if (error != null)
          ListTile(
            key: const ValueKey(('vacuum', 'error')),
            leading: Icon(
              Icons.error_outline,
              color: Theme.of(context).colorScheme.error,
            ),
            title: Text(error),
          ),
        Expanded(child: Center(child: _status(context, vacuum))),
      ],
    );
  }

  Widget _status(BuildContext context, Vacuum vacuum) {
    final theme = Theme.of(context);
    final state = vacuum.online ? vacuum.state : null;
    final label = switch ((state, vacuum.progress)) {
      (null, _) => 'Not responding',
      (final state?, final progress?) => '${titleFromName(state)} · $progress%',
      (final state?, null) => titleFromName(state),
    };
    final clean = [
      if (vacuum.cleanAreaM2 case final area?) '$area m²',
      if (vacuum.cleanSeconds case final seconds?) '${seconds ~/ 60} min',
    ].join(' · ');
    final details = theme.textTheme.titleMedium?.copyWith(
      color: theme.colorScheme.onSurfaceVariant,
    );
    final problem = TextStyle(color: theme.colorScheme.error);

    return SingleChildScrollView(
      padding: const EdgeInsets.all(24),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Icon(
            Icons.cleaning_services_outlined,
            size: 120,
            color: state != null
                ? theme.colorScheme.onSurface
                : theme.colorScheme.onSurface.withValues(alpha: 0.38),
          ),
          const SizedBox(height: 16),
          Text(
            label,
            key: const ValueKey(('vacuum', 'state')),
            textAlign: TextAlign.center,
            style: theme.textTheme.headlineMedium,
          ),
          // Anything else is from before it stopped responding.
          if (state != null) ...[
            if (vacuum.battery case final battery?) ...[
              const SizedBox(height: 8),
              Text('Battery $battery%', style: details),
            ],
            if (clean.isNotEmpty) ...[
              const SizedBox(height: 8),
              Text(clean, style: details),
            ],
            if (vacuum.error case final code?) ...[
              const SizedBox(height: 16),
              Text('Error $code', style: problem),
            ],
            if (vacuum.dockError case final code?) ...[
              const SizedBox(height: 16),
              Text('Dock error $code', style: problem),
            ],
          ],
        ],
      ),
    );
  }
}
