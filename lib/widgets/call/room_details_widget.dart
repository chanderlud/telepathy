import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/contacts/peer_menu.dart';

class RoomDetailsWidget extends StatelessWidget {
  const RoomDetailsWidget({super.key});

  @override
  Widget build(BuildContext context) {
    final telepathy = context.read<Telepathy>();
    final stateController = context.watch<StateController>();
    final player = context.read<SoundPlayer>();
    final profilesController = context.watch<ProfilesController>();

    final Room? room = stateController.activeRoom;
    if (room == null) return const SizedBox.shrink();

    final List<String> online = [...room.online, profilesController.peerId];
    final List<String> offline =
        room.peerIds.where((p) => !online.contains(p)).toList();

    return TpSurface(
      padding: const EdgeInsets.only(bottom: 12, left: 12, right: 12, top: 8),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 7),
            child: Row(
              children: [
                Expanded(
                  child: Text(
                    room.nickname,
                    style: const TextStyle(fontSize: 20),
                    overflow: TextOverflow.ellipsis,
                    maxLines: 1,
                  ),
                ),
                const SizedBox(width: 8),
                Text(
                  '${online.length}/${room.peerIds.length} online',
                  style: TextStyle(
                      fontSize: 13, color: context.tp.colors.textMuted),
                ),
                const SizedBox(width: 4),
                TpIconButton(
                  density: TpDensity.comfortable,
                  tooltip: 'Leave room',
                  icon: const TpIcon(
                    TpIcons.phoneOff,
                    semanticLabel: 'End call icon',
                    size: 32,
                  ),
                  onPressed: () async {
                    outgoingSoundHandle?.cancel();
                    stateController.cancelCurrentStartOperation();

                    if (!stateController.beginCallEnding()) return;
                    await telepathy.endCall(callId: stateController.callId);
                    stateController.endOfCall();

                    List<int> bytes = await readSeaBytes('call_ended');
                    otherSoundHandle = await playSoundEffect(
                      player: player,
                      bytes: bytes,
                      sound: 'call-ended',
                    );
                  },
                ),
              ],
            ),
          ),
          Flexible(
            child: SingleChildScrollView(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  _MemberSection(
                    label: 'Online',
                    color: context.tp.colors.success,
                    peerIds: online,
                  ),
                  if (offline.isNotEmpty)
                    _MemberSection(
                      label: 'Offline',
                      color: context.tp.colors.offline,
                      peerIds: offline,
                    ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}

class _MemberSection extends StatelessWidget {
  final String label;
  final Color color;
  final List<String> peerIds;

  const _MemberSection({
    required this.label,
    required this.color,
    required this.peerIds,
  });

  @override
  Widget build(BuildContext context) {
    if (peerIds.isEmpty) return const SizedBox.shrink();

    return Padding(
      padding: const EdgeInsets.only(left: 8, right: 8, top: 4, bottom: 4),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(
            // Count-first phrasing matches the header's "N/M online" counter.
            '${peerIds.length} ${label.toLowerCase()}',
            style: TextStyle(fontSize: 12, color: context.tp.colors.textMuted),
          ),
          const SizedBox(height: 6),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              for (final String peerId in peerIds)
                MemberStatusChip(peerId: peerId, dotColor: color),
            ],
          ),
        ],
      ),
    );
  }
}

/// A member of a room, with the [PeerMenu] of anyone but the user. Pass
/// [dotColor] only where the online state is authoritative.
class MemberStatusChip extends StatelessWidget {
  final String peerId;
  final Color? dotColor;

  const MemberStatusChip({super.key, required this.peerId, this.dotColor});

  @override
  Widget build(BuildContext context) {
    final profilesController = context.watch<ProfilesController>();
    final bool isUser = peerId == profilesController.peerId;
    final String name =
        isUser ? 'You' : profilesController.nicknameOf(peerId) ?? 'Anonymous';

    final Widget chip = TpChip(
      // The chip fill matches some dialog surfaces, so the outline keeps it
      // legible in every context.
      outlined: true,
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (dotColor != null) ...[
            Container(
              width: 8,
              height: 8,
              decoration:
                  BoxDecoration(color: dotColor, shape: BoxShape.circle),
            ),
            const SizedBox(width: 7),
          ],
          Flexible(
            child: Text(
              name,
              style: const TextStyle(fontSize: 13),
              overflow: TextOverflow.ellipsis,
              maxLines: 1,
            ),
          ),
        ],
      ),
    );
    if (isUser) return chip;

    return PeerMenu(
      peerId: peerId,
      builder: (BuildContext context, VoidCallback toggle) => TpPressable(
        onPressed: toggle,
        borderRadius: BorderRadius.circular(context.tp.radii.chip),
        child: chip,
      ),
    );
  }
}
