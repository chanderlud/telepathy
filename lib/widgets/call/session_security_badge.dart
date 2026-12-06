import 'package:collection/collection.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/theme/tokens.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/screens/settings/view.dart';
import 'package:telepathy/widgets/common/index.dart';

/// One connected participant of the active call and its session status.
class SecurityParticipant {
  const SecurityParticipant(this.name, this.status, {required this.isContact});

  final String name;
  final SessionStatus_Connected status;
  final bool isContact;

  SessionSecurity get security => status.security;
}

/// The connected participants of the active call or room.
List<SecurityParticipant> activeCallParticipants(
    StateController state, ProfilesController profiles) {
  final Contact? contact = state.activeContact;
  final Room? room = state.activeRoom;
  final List<String> peerIds = contact != null
      ? [contact.peerId()]
      : room != null
          ? room.online.toList()
          : const [];

  return [
    for (final String peerId in peerIds)
      if (state.sessions[peerId] case final SessionStatus_Connected status)
        () {
          final Contact? known = profiles.contacts.values
              .firstWhereOrNull((c) => c.peerId() == peerId);
          return SecurityParticipant(
              known?.nickname() ?? 'Room member · ${shortPeerId(peerId)}',
              status,
              isContact: known != null);
        }(),
  ];
}

/// The call card's encryption pill. Tapping it switches the card between the call
/// statistics and [SessionSecurityDetails].
class SessionSecurityBadge extends StatelessWidget {
  const SessionSecurityBadge({
    super.key,
    required this.participants,
    required this.expanded,
    required this.onToggle,
  });

  final List<SecurityParticipant> participants;
  final bool expanded;
  final VoidCallback onToggle;

  @override
  Widget build(BuildContext context) {
    final int postQuantum =
        participants.where((p) => p.security.postQuantum).length;
    final bool allPostQuantum = postQuantum == participants.length;
    final bool mixed = !allPostQuantum && participants.length > 1;
    // The call card is narrow, so a mixed room uses the short form.
    final String label = allPostQuantum
        ? 'Post-quantum'
        : (mixed ? '$postQuantum of ${participants.length} PQ' : 'Classical');
    final String spoken = mixed
        ? '$postQuantum of ${participants.length} members post-quantum'
        : label;

    return StatusChip(
      label: label,
      tone: allPostQuantum ? StatusTone.positive : StatusTone.caution,
      icon: allPostQuantum ? postQuantumIcon : classicalIcon,
      expanded: expanded,
      semanticsLabel: 'Encryption: $spoken',
      onTap: onToggle,
    );
  }
}

/// The negotiated parameters of the active call, shown inside the call card.
class SessionSecurityDetails extends StatelessWidget {
  const SessionSecurityDetails({
    super.key,
    required this.participants,
    required this.isRoom,
  });

  final List<SecurityParticipant> participants;
  final bool isRoom;

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        if (isRoom) ..._roomBody() else ..._callBody(participants.single),
        const SizedBox(height: 10),
        SoftButton(
          label: 'Connection details',
          onPressed: () => openSettings(context,
              initialSection: SettingsSection.connections),
        ),
      ],
    );
  }

  List<Widget> _callBody(SecurityParticipant participant) {
    final SessionSecurity security = participant.security;
    return [
      // The pill already says "Post-quantum"; only a classical call needs a reason.
      if (!security.postQuantum) ...[
        Text(
            "${participant.name}'s app didn't offer a post-quantum key exchange.",
            style: TelepathyText.caption),
        const SizedBox(height: 8),
      ],
      DetailList(entries: [
        DetailEntry('Key exchange', keyExchangeLabel(security.keyExchange)),
        DetailEntry('Cipher', cipherSuiteLabel(security.cipherSuite)),
        const DetailEntry('Protocol', 'TLS 1.3 over QUIC'),
        DetailEntry('Identity',
            participant.isContact ? 'Ed25519, matches contact' : 'Ed25519'),
        DetailEntry(
            'Route',
            participant.status.relayed
                ? 'Relay ${participant.status.remoteAddress}'
                : 'Direct ${participant.status.remoteAddress}'),
      ]),
    ];
  }

  List<Widget> _roomBody() {
    return [
      const Text(
        'Each member has a separate encrypted link to you.',
        style: TelepathyText.caption,
      ),
      const SizedBox(height: 4),
      for (final SecurityParticipant participant in participants)
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 5),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Padding(
                padding: const EdgeInsets.only(top: 2),
                child: securityIcon(participant.security),
              ),
              const SizedBox(width: 8),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(participant.name,
                        style: TelepathyText.body.copyWith(fontSize: 13),
                        overflow: TextOverflow.ellipsis,
                        maxLines: 1),
                    Text(
                        '${keyExchangeLabel(participant.security.keyExchange)}, '
                        '${cipherSuiteLabel(participant.security.cipherSuite)}',
                        style: TelepathyText.caption),
                  ],
                ),
              ),
            ],
          ),
        ),
    ];
  }
}

/// Shield icon for a session: green when post-quantum, amber when classical.
Widget securityIcon(SessionSecurity security, {double size = 16}) => StatusIcon(
      icon: security.postQuantum ? postQuantumIcon : classicalIcon,
      tone: security.postQuantum ? StatusTone.positive : StatusTone.caution,
      semanticsLabel: security.postQuantum
          ? 'Post-quantum encryption'
          : 'Classical encryption',
      size: size,
    );
