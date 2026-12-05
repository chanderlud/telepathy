import 'package:collection/collection.dart';
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/theme/tokens.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/screens/settings/view.dart';
import 'package:telepathy/widgets/common/index.dart';

/// One connected participant of the active call and its session status.
class _Participant {
  const _Participant(this.name, this.status, {required this.isContact});

  final String name;
  final SessionStatus_Connected status;
  final bool isContact;
}

/// Shows whether the active call's sessions use post-quantum key exchange; tapping it
/// opens the negotiated parameters.
class SessionSecurityBadge extends StatefulWidget {
  const SessionSecurityBadge({super.key});

  @override
  State<SessionSecurityBadge> createState() => _SessionSecurityBadgeState();
}

class _SessionSecurityBadgeState extends State<SessionSecurityBadge> {
  @override
  Widget build(BuildContext context) {
    final StateController state = context.watch<StateController>();
    final ProfilesController profiles = context.watch<ProfilesController>();
    final List<_Participant> participants = _participants(state, profiles);
    if (participants.isEmpty) return const SizedBox.shrink();

    final int postQuantum =
        participants.where((p) => p.status.security.postQuantum).length;
    final bool allPostQuantum = postQuantum == participants.length;
    final bool mixed = !allPostQuantum && participants.length > 1;
    final String label = allPostQuantum
        ? 'Post-quantum'
        : (mixed
            ? '$postQuantum of ${participants.length} post-quantum'
            : 'Classical');
    // The call card is narrow; a mixed room uses the short form on the card itself.
    final String compactLabel =
        mixed ? '$postQuantum of ${participants.length} PQ' : label;
    final StatusTone tone =
        allPostQuantum ? StatusTone.positive : StatusTone.caution;
    final String icon = allPostQuantum ? postQuantumIcon : classicalIcon;

    return AnchoredPopover(
      contentBuilder: (_, close) => _SecurityPanel(
        participants: participants,
        isRoom: state.activeRoom != null,
        chip: StatusChip(label: label, tone: tone, icon: icon),
        onOpenDetails: () {
          close();
          openSettings(context, initialSection: SettingsSection.connections);
        },
      ),
      anchorBuilder: (_, toggle) => StatusChip(
        label: compactLabel,
        tone: tone,
        icon: icon,
        semanticsLabel: 'Encryption: $label. Show details',
        onTap: toggle,
      ),
    );
  }

  List<_Participant> _participants(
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
            return _Participant(
                known?.nickname() ?? 'Room member · ${shortPeerId(peerId)}',
                status,
                isContact: known != null);
          }(),
    ];
  }
}

class _SecurityPanel extends StatelessWidget {
  const _SecurityPanel({
    required this.participants,
    required this.isRoom,
    required this.chip,
    required this.onOpenDetails,
  });

  final List<_Participant> participants;
  final bool isRoom;
  final Widget chip;
  final VoidCallback onOpenDetails;

  @override
  Widget build(BuildContext context) {
    final EncryptionPolicy policy =
        context.select<PreferencesController, EncryptionPolicy>(
            (controller) => controller.encryptionPolicy);

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Align(alignment: Alignment.centerLeft, child: chip),
        const SizedBox(height: 8),
        if (isRoom) ..._roomBody() else ..._callBody(participants.single),
        const SizedBox(height: 14),
        Row(
          children: [
            Expanded(
              child: Text(
                policy == EncryptionPolicy.requirePostQuantum
                    ? 'Policy: post-quantum only'
                    : 'Policy: prefer post-quantum',
                style: TelepathyText.caption,
              ),
            ),
            SoftButton(label: 'Connection details', onPressed: onOpenDetails),
          ],
        ),
      ],
    );
  }

  List<Widget> _callBody(_Participant participant) {
    final SessionSecurity security = participant.status.security;
    final String route = participant.status.relayed
        ? 'Relay · ${participant.status.remoteAddress}'
        : 'Direct · ${participant.status.remoteAddress}';
    return [
      Text(
        security.postQuantum
            ? 'This call uses a key exchange designed to resist future quantum '
                'computers, combined with classical X25519.'
            : 'This call is end-to-end encrypted with classical ${keyExchangeLabel(security.keyExchange)}. '
                "${participant.name}'s app didn't offer a post-quantum key exchange.",
        style: TelepathyText.caption,
      ),
      const SizedBox(height: 10),
      DetailList(entries: [
        DetailEntry(
            'Key exchange',
            isHybridKeyExchange(security.keyExchange)
                ? '${keyExchangeLabel(security.keyExchange)} (hybrid)'
                : keyExchangeLabel(security.keyExchange)),
        DetailEntry('Cipher', cipherSuiteLabel(security.cipherSuite)),
        const DetailEntry('Protocol', 'TLS 1.3 over QUIC'),
        DetailEntry('Peer identity',
            participant.isContact ? 'Ed25519 · matches contact' : 'Ed25519'),
        DetailEntry('Route', route),
      ]),
    ];
  }

  List<Widget> _roomBody() {
    return [
      const Text(
        'Each member has a separate encrypted link to you, so protection is '
        'shown per member.',
        style: TelepathyText.caption,
      ),
      const SizedBox(height: 6),
      for (final _Participant participant in participants)
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 5),
          child: Row(
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(participant.name,
                        style: TelepathyText.label.copyWith(fontSize: 13),
                        overflow: TextOverflow.ellipsis,
                        maxLines: 1),
                    Text(
                        '${keyExchangeLabel(participant.status.security.keyExchange)} · '
                        '${cipherSuiteLabel(participant.status.security.cipherSuite)}',
                        style: TelepathyText.caption),
                  ],
                ),
              ),
              const SizedBox(width: 8),
              participant.status.security.postQuantum
                  ? const StatusChip(
                      label: 'PQ',
                      tone: StatusTone.positive,
                      icon: postQuantumIcon,
                      semanticsLabel: 'Post-quantum')
                  : const StatusChip(
                      label: 'Classical',
                      tone: StatusTone.caution,
                      icon: classicalIcon),
            ],
          ),
        ),
    ];
  }
}
