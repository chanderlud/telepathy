import 'dart:async';

import 'package:collection/collection.dart';
import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/theme/tokens.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/widgets/call/session_security_badge.dart'
    show securityIcon;
import 'package:telepathy/widgets/common/index.dart';

/// Settings section for the session encryption policy and the live connection table.
class ConnectionsSettings extends StatelessWidget {
  const ConnectionsSettings({super.key});

  @override
  Widget build(BuildContext context) {
    return const Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        _EncryptionPolicySection(),
        SizedBox(height: 32),
        ActiveConnections(),
        SizedBox(height: 24),
      ],
    );
  }
}

class _EncryptionPolicySection extends StatelessWidget {
  const _EncryptionPolicySection();

  @override
  Widget build(BuildContext context) {
    final EncryptionPolicy policy =
        context.select<PreferencesController, EncryptionPolicy>(
            (controller) => controller.encryptionPolicy);

    void select(EncryptionPolicy value) {
      context.read<PreferencesController>().updateEncryptionPolicy(value);
      context.read<Telepathy>().setEncryptionPolicy(policy: value);
    }

    final bool required = policy == EncryptionPolicy.requirePostQuantum;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        const Text('Session encryption', style: TelepathyText.heading),
        const SizedBox(height: 8),
        // Same row shape as the Networking toggles.
        Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [
            const Text('Post-quantum only',
                style: TextStyle(fontWeight: FontWeight.w600)),
            CustomSwitch(
              value: required,
              disabled: kIsWeb,
              onChanged: (bool value) => select(value
                  ? EncryptionPolicy.requirePostQuantum
                  : EncryptionPolicy.preferPostQuantum),
            ),
          ],
        ),
        const Text(
          kIsWeb
              ? "Not available in the web app, which can't use post-quantum "
                  'key exchange yet.'
              : 'Telepathy always offers X25519 + ML-KEM-768 and falls back to '
                  "classical X25519 when the other device can't use it. Turn "
                  'this on to refuse those sessions instead.',
          style: TelepathyText.caption,
        ),
        if (required) ...[
          const SizedBox(height: 14),
          // Same treatment as the Networking page warning.
          const Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              StatusIcon(
                icon: classicalIcon,
                tone: StatusTone.caution,
                semanticsLabel: 'Warning',
                size: 20,
              ),
              SizedBox(width: 8),
              Expanded(
                child: Text(
                  "Contacts using the web app can't connect to you while this "
                  "is on. Sessions that aren't post-quantum end right away.",
                  style: TextStyle(
                    color: Color(0xFFFF8F00),
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
            ],
          ),
        ],
      ],
    );
  }
}

/// Live table of every session's encryption and network paths, refreshed every second.
class ActiveConnections extends StatefulWidget {
  const ActiveConnections({super.key});

  @override
  State<ActiveConnections> createState() => _ActiveConnectionsState();
}

class _ActiveConnectionsState extends State<ActiveConnections> {
  Timer? _timer;
  List<ConnectionDetails>? _details;
  final Set<String> _expanded = {};

  @override
  void initState() {
    super.initState();
    _refresh();
    _timer = Timer.periodic(const Duration(seconds: 1), (_) => _refresh());
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  Future<void> _refresh() async {
    final List<ConnectionDetails> details =
        await context.read<Telepathy>().connectionDetails();
    if (!mounted) return;
    setState(() => _details = details);
  }

  @override
  Widget build(BuildContext context) {
    final ProfilesController profiles = context.watch<ProfilesController>();
    final List<ConnectionDetails>? details = _details;

    String nameOf(String peerId) {
      final Contact? contact = profiles.contacts.values
          .firstWhereOrNull((c) => c.peerId() == peerId);
      return contact?.nickname() ?? 'Room member · ${shortPeerId(peerId)}';
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        const Row(
          crossAxisAlignment: CrossAxisAlignment.end,
          children: [
            Expanded(
                child:
                    Text('Active connections', style: TelepathyText.heading)),
            Text('Updated every second', style: TelepathyText.caption),
          ],
        ),
        const SizedBox(height: 10),
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
          decoration: BoxDecoration(
            color: TelepathyColors.panel,
            borderRadius: BorderRadius.circular(10),
          ),
          child: details == null
              ? const SizedBox(height: 48)
              : details.isEmpty
                  ? const Padding(
                      padding: EdgeInsets.symmetric(vertical: 16),
                      child: Text(
                          'No active connections. Sessions appear here once a contact is online.',
                          style: TelepathyText.caption),
                    )
                  : LayoutBuilder(builder: (context, constraints) {
                      final bool compact = constraints.maxWidth < 520;
                      return Column(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          _HeaderRow(compact: compact),
                          for (final ConnectionDetails session in details) ...[
                            _SessionRow(
                              name: nameOf(session.peerId),
                              session: session,
                              compact: compact,
                              expanded: _expanded.contains(session.peerId),
                              isLast: identical(session, details.last),
                              onToggle: () => setState(() {
                                if (!_expanded.remove(session.peerId)) {
                                  _expanded.add(session.peerId);
                                }
                              }),
                            ),
                            if (_expanded.contains(session.peerId))
                              _SessionDetails(session: session),
                          ],
                        ],
                      );
                    }),
        ),
      ],
    );
  }
}

/// Column layout shared by the header and session rows.
List<Widget> _cells(List<Widget> children, {required bool compact}) {
  const List<int> flex = [30, 20, 13, 10, 10, 17];
  return [
    for (int i = 0; i < children.length; i++)
      if (!(compact && i == 5))
        Expanded(
          flex: flex[i],
          child: Align(
            alignment: i >= 3 ? Alignment.centerRight : Alignment.centerLeft,
            child: children[i],
          ),
        ),
  ];
}

class _HeaderRow extends StatelessWidget {
  const _HeaderRow({required this.compact});

  final bool compact;

  @override
  Widget build(BuildContext context) {
    const TextStyle style = TextStyle(
        fontSize: 12,
        fontWeight: FontWeight.w600,
        color: TelepathyColors.muted);
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 8),
      decoration: const BoxDecoration(
          border: Border(bottom: BorderSide(color: TelepathyColors.divider))),
      child: Row(
        children: _cells(const [
          Text('Peer', style: style),
          Text('Encryption', style: style),
          Text('Route', style: style),
          Text('RTT', style: style),
          Text('Loss', style: style),
          Text('Up / down', style: style),
        ], compact: compact),
      ),
    );
  }
}

/// The path iroh currently uses, or the first known path.
PathDetails? _selectedPath(ConnectionDetails session) =>
    session.paths.firstWhereOrNull((path) => path.selected) ??
    session.paths.firstOrNull;

String _routeLabel(PathDetails? path) => switch (path?.kind) {
      PathKind.relay => 'Relay',
      PathKind.directIpv4 || PathKind.directIpv6 => 'Direct',
      _ => '—',
    };

class _SessionRow extends StatefulWidget {
  const _SessionRow({
    required this.name,
    required this.session,
    required this.compact,
    required this.expanded,
    required this.isLast,
    required this.onToggle,
  });

  final String name;
  final ConnectionDetails session;
  final bool compact;
  final bool expanded;

  /// The panel's own padding closes the table, so the last row has no rule.
  final bool isLast;
  final VoidCallback onToggle;

  @override
  State<_SessionRow> createState() => _SessionRowState();
}

class _SessionRowState extends State<_SessionRow> {
  bool _hovered = false;

  @override
  Widget build(BuildContext context) {
    final ConnectionDetails session = widget.session;
    final PathDetails? path = _selectedPath(session);
    final int sent =
        session.paths.fold(0, (sum, p) => sum + p.sentPackets.toInt());
    final int lost =
        session.paths.fold(0, (sum, p) => sum + p.lostPackets.toInt());
    const TextStyle value = TextStyle(
        fontSize: 13,
        color: TelepathyColors.foreground,
        fontFeatures: [FontFeature.tabularFigures()]);

    return Semantics(
      container: true,
      button: true,
      expanded: widget.expanded,
      label: 'Connection with ${widget.name}',
      child: MouseRegion(
        cursor: SystemMouseCursors.click,
        onEnter: (_) => setState(() => _hovered = true),
        onExit: (_) => setState(() => _hovered = false),
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: widget.onToggle,
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 9),
            decoration: BoxDecoration(
              color: _hovered ? const Color(0x08FFFFFF) : null,
              border: widget.expanded || widget.isLast
                  ? null
                  : const Border(
                      bottom: BorderSide(color: TelepathyColors.divider)),
            ),
            child: Row(
              children: _cells([
                Text(widget.name,
                    style: TelepathyText.label.copyWith(fontSize: 13),
                    overflow: TextOverflow.ellipsis,
                    maxLines: 1),
                // Narrow tables show the shield alone, as the contact rows do.
                if (widget.compact)
                  securityIcon(session.security)
                else if (session.security.postQuantum)
                  const StatusChip(
                      label: 'PQ',
                      tone: StatusTone.positive,
                      icon: postQuantumIcon,
                      semanticsLabel: 'Post-quantum')
                else
                  const StatusChip(
                      label: 'Classical',
                      tone: StatusTone.caution,
                      icon: classicalIcon),
                Text(_routeLabel(path), style: value),
                Text(path == null ? '—' : '${path.rttMs} ms', style: value),
                Text(formatLoss(lost, sent), style: value),
                Text(
                    formatRatePair(session.uploadBytesPerSecond.toInt(),
                        session.downloadBytesPerSecond.toInt()),
                    style: value,
                    maxLines: 1),
              ], compact: widget.compact),
            ),
          ),
        ),
      ),
    );
  }
}

class _SessionDetails extends StatelessWidget {
  const _SessionDetails({required this.session});

  final ConnectionDetails session;

  @override
  Widget build(BuildContext context) {
    final SessionSecurity security = session.security;
    final PathDetails? path = _selectedPath(session);
    final BigInt? estimate = path?.bandwidthEstimate;

    return Container(
      width: double.infinity,
      margin: const EdgeInsets.only(bottom: 6),
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
      decoration: BoxDecoration(
        color: TelepathyColors.background,
        borderRadius: BorderRadius.circular(8),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Wrap(
            spacing: 28,
            runSpacing: 4,
            children: [
              ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 330),
                child: DetailList(entries: [
                  DetailEntry('Key exchange', security.keyExchange,
                      monospace: true),
                  DetailEntry('Cipher', security.cipherSuite, monospace: true),
                  DetailEntry('Peer ID', shortPeerId(session.peerId),
                      monospace: true),
                  DetailEntry('Connected',
                      formatDuration(session.connectedSeconds.toInt())),
                ]),
              ),
              if (path != null)
                ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 240),
                  child: DetailList(entries: [
                    DetailEntry('Congestion window',
                        formatBytes(path.congestionWindow.toInt()),
                        monospace: true),
                    DetailEntry(
                        'Bandwidth est.',
                        estimate == null
                            ? '—'
                            : formatBitRate(estimate.toInt()),
                        monospace: true),
                    DetailEntry('Congestion events', '${path.congestionEvents}',
                        monospace: true),
                  ]),
                ),
            ],
          ),
          const SizedBox(height: 10),
          const Text('Paths', style: TelepathyText.label),
          const SizedBox(height: 4),
          for (final PathDetails path in session.paths) _PathRow(path: path),
        ],
      ),
    );
  }
}

class _PathRow extends StatelessWidget {
  const _PathRow({required this.path});

  final PathDetails path;

  @override
  Widget build(BuildContext context) {
    final String kind = switch (path.kind) {
      PathKind.directIpv4 => 'Direct IPv4',
      PathKind.directIpv6 => 'Direct IPv6',
      PathKind.relay => 'Relay',
      PathKind.other => 'Other',
    };
    const TextStyle value = TextStyle(
        fontSize: 13,
        color: TelepathyColors.foreground,
        fontFeatures: [FontFeature.tabularFigures()]);

    return Container(
      padding: const EdgeInsets.symmetric(vertical: 7),
      decoration: const BoxDecoration(
          border: Border(top: BorderSide(color: TelepathyColors.divider))),
      child: Row(
        children: [
          SizedBox(
            width: 18,
            child: path.selected
                ? Semantics(
                    label: 'Selected path',
                    child: Container(
                      width: 8,
                      height: 8,
                      decoration: const BoxDecoration(
                          shape: BoxShape.circle,
                          color: TelepathyColors.positive),
                    ),
                  )
                : null,
          ),
          Expanded(flex: 22, child: Text(kind, style: value)),
          Expanded(
            flex: 40,
            child: Text(path.address,
                style: TelepathyText.mono,
                overflow: TextOverflow.ellipsis,
                maxLines: 1),
          ),
          Expanded(
            flex: 14,
            child: Text('${path.rttMs} ms',
                style: value, textAlign: TextAlign.right),
          ),
          Expanded(
            flex: 22,
            child: Text('${path.lostPackets} / ${path.sentPackets}',
                style: value, textAlign: TextAlign.right),
          ),
        ],
      ),
    );
  }
}
