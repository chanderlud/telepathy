import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/call/room_member_row.dart';
import 'package:telepathy/widgets/contacts/call_start_lifecycle.dart';
import 'package:telepathy/widgets/contacts/peer_menu.dart';
import 'package:telepathy/widgets/meters/index.dart';

/// The current room in place of the contacts list.
class RoomDetailsWidget extends StatelessWidget {
  /// Shows the latency and traffic of the room, for layouts without the call
  /// details beside this.
  final bool showsStatistics;

  const RoomDetailsWidget({super.key, this.showsStatistics = false});

  @override
  Widget build(BuildContext context) {
    final telepathy = context.read<Telepathy>();
    final stateController = context.watch<StateController>();
    final player = context.read<SoundPlayer>();
    final profilesController = context.watch<ProfilesController>();

    final Room? room = stateController.activeRoom;
    if (room == null) return const SizedBox.shrink();

    final List<_Member> members = _membersOf(room, profilesController);
    final int online = members.where((_Member member) => member.online).length;

    return TpSurface(
      padding: const EdgeInsets.only(bottom: 12, left: 12, right: 12, top: 4),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.only(left: 8, right: 4, bottom: 4),
            child: Row(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        room.nickname,
                        style: context.tp.type.heading,
                        overflow: TextOverflow.ellipsis,
                        maxLines: 1,
                      ),
                      _RoomSummary(
                        online: '$online/${members.length} online',
                        showsLatency: showsStatistics,
                      ),
                    ],
                  ),
                ),
                const SizedBox(width: 8),
                TpIconButton(
                  density: TpDensity.comfortable,
                  tooltip: 'Leave room',
                  icon: const TpIcon(
                    TpIcons.phoneOff,
                    semanticLabel: 'End call icon',
                    size: 32,
                  ),
                  onPressed: () => endCallOnScreen(
                    stateController: stateController,
                    telepathy: telepathy,
                    player: player,
                  ),
                ),
              ],
            ),
          ),
          Expanded(
            child: TpSurface(
              tone: TpSurfaceTone.sunken,
              padding: const EdgeInsets.symmetric(vertical: 2),
              child: _MemberGrid(
                members: members,
                showsTraffic: showsStatistics,
              ),
            ),
          ),
        ],
      ),
    );
  }

  /// The members by name, first those who are online. The user is the last of
  /// them, because their row has nothing to adjust.
  List<_Member> _membersOf(Room room, ProfilesController profiles) {
    final Set<String> online = <String>{...room.online, profiles.peerId};
    final Set<String> peerIds = <String>{
      // The backend names the members who join in this form.
      for (final String peerId in room.peerIds)
        profiles.canonicalPeerId(peerId),
    };
    final Map<String, String> contacts = <String, String>{
      for (final Contact contact in profiles.contacts.values)
        contact.peerId(): contact.nickname(),
    };
    final List<_Member> members = <_Member>[
      for (final String peerId in peerIds)
        (
          peerId: peerId,
          nickname: contacts[peerId] ?? profiles.blocked[peerId],
          online: online.contains(peerId),
          isUser: peerId == profiles.peerId,
        ),
    ];

    int rank(_Member member) => !member.online
        ? 2
        : member.isUser
            ? 1
            : 0;
    String sortName(_Member member) =>
        member.nickname?.toLowerCase() ?? '\uffff${member.peerId}';
    return members
      ..sort((_Member a, _Member b) {
        final int byRank = rank(a).compareTo(rank(b));
        return byRank != 0 ? byRank : sortName(a).compareTo(sortName(b));
      });
  }
}

typedef _Member = ({
  String peerId,
  String? nickname,
  bool online,
  bool isUser,
});

class _RoomSummary extends StatelessWidget {
  final String online;
  final bool showsLatency;

  const _RoomSummary({required this.online, required this.showsLatency});

  @override
  Widget build(BuildContext context) {
    final TextStyle style =
        context.tp.type.small.copyWith(color: context.tp.colors.textMuted);
    return Row(
      children: [
        Text(online, style: style),
        if (showsLatency) ...[
          const SizedBox(width: 12),
          Flexible(
            child: FittedBox(
              fit: BoxFit.scaleDown,
              alignment: Alignment.centerLeft,
              child: DefaultTextStyle.merge(
                style: style,
                child: const RoomLatencyLabel(iconSize: 14),
              ),
            ),
          ),
        ],
      ],
    );
  }
}

/// The latency to the member with the slowest connection.
class RoomLatencyLabel extends StatelessWidget {
  final double iconSize;

  const RoomLatencyLabel({super.key, this.iconSize = 24});

  @override
  Widget build(BuildContext context) => TpTooltip(
        message: 'Highest latency in the room',
        child: Selector<StatisticsController, int?>(
          selector: (_, StatisticsController statistics) =>
              statistics.roomLatency,
          builder: (_, int? latency, __) =>
              LatencyLabel(latency: latency, prefix: 'Max', iconSize: iconSize),
        ),
      );
}

class _MemberGrid extends StatefulWidget {
  final List<_Member> members;
  final bool showsTraffic;

  const _MemberGrid({required this.members, required this.showsTraffic});

  @override
  State<_MemberGrid> createState() => _MemberGridState();
}

class _MemberGridState extends State<_MemberGrid> {
  static const double _minRowHeight = 46;
  static const double _minColumnWidth = 240;
  static const int _maxColumns = 3;

  final ScrollController _scroll = ScrollController();

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final List<_Member> members = widget.members;
    final TpThemeData theme = context.tp;
    final double textScale =
        math.max(1, MediaQuery.textScalerOf(context).scale(14) / 14);
    final Map<Key, int> indexOf = <Key, int>{
      for (final (int index, _Member member) in members.indexed)
        ValueKey<String>(member.peerId): index,
    };

    return LayoutBuilder(
        builder: (BuildContext context, BoxConstraints constraints) {
      final int columns = (constraints.maxWidth / (_minColumnWidth * textScale))
          .floor()
          .clamp(1, _maxColumns);
      final double minRowHeight = _minRowHeight * textScale;
      // Whole rows fill the panel, unless large text makes one taller than it.
      final int rowsInView = math.max(1, constraints.maxHeight ~/ minRowHeight);
      final double rowHeight =
          math.max(minRowHeight, constraints.maxHeight / rowsInView);
      final int rows = (members.length / columns).ceil();
      final bool scrolls =
          rows > rowsInView || rowHeight > constraints.maxHeight;

      return RawScrollbar(
        controller: _scroll,
        // The rows end at the edge of the panel, so only the thumb tells that
        // there are more.
        thumbVisibility: true,
        thickness: 4,
        radius: const Radius.circular(2),
        thumbColor: theme.colors.borderMuted,
        crossAxisMargin: 2,
        mainAxisMargin: 4,
        child: ScrollConfiguration(
          behavior: ScrollConfiguration.of(context).copyWith(scrollbars: false),
          child: GridView.builder(
            controller: _scroll,
            padding: EdgeInsets.only(right: scrolls ? theme.space.xs : 0),
            gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
              crossAxisCount: columns,
              mainAxisExtent: rowHeight,
            ),
            itemCount: members.length,
            // Keeps the open menu of a member whose row moves.
            findChildIndexCallback: (Key key) => indexOf[key],
            itemBuilder: (BuildContext context, int index) {
              final _Member member = members[index];
              return Padding(
                key: ValueKey<String>(member.peerId),
                padding: EdgeInsets.symmetric(
                    horizontal: theme.space.xs, vertical: theme.space.xxs),
                child: member.isUser
                    ? RoomSelfRow(showsTraffic: widget.showsTraffic)
                    : RoomMemberRow(
                        peerId: member.peerId,
                        nickname: member.nickname,
                        online: member.online,
                      ),
              );
            },
          ),
        ),
      );
    });
  }
}

/// A member of a room, with the [PeerMenu] of anyone but the user.
class MemberStatusChip extends StatelessWidget {
  final String peerId;

  const MemberStatusChip({super.key, required this.peerId});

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
      child: Text(
        name,
        style: context.tp.type.caption,
        overflow: TextOverflow.ellipsis,
        maxLines: 1,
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
