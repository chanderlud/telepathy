import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/formatting.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/contacts/contact_row_style.dart';
import 'package:telepathy/widgets/contacts/peer_menu.dart';
import 'package:telepathy/widgets/meters/index.dart';

/// Such as "+4 dB". Shows a fraction only when there is one.
String formatVolume(double decibel) {
  final double rounded = (decibel * 10).round() / 10;
  final String number =
      rounded.toStringAsFixed(rounded == rounded.roundToDouble() ? 0 : 1);
  return '${rounded > 0 ? '+' : ''}$number dB';
}

/// The inset of a [TpMenuItem]'s label, for the text above it.
double _menuInset(TpThemeData theme) =>
    tpIsDesktop(defaultTargetPlatform) ? theme.space.base : theme.space.lg;

/// A member of the current room with the latency to them. Pressing it opens a
/// menu with their volume, the traffic with them and [PeerMenu]'s actions.
class RoomMemberRow extends StatelessWidget {
  final String peerId;

  /// Null for a member who is not a contact.
  final String? nickname;
  final bool online;

  const RoomMemberRow({
    super.key,
    required this.peerId,
    required this.nickname,
    required this.online,
  });

  static const double _menuWidth = 260;

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final TextStyle hint =
        theme.type.small.copyWith(color: theme.colors.textHint);
    final ProfilesController profiles = context.read<ProfilesController>();

    return PeerMenu(
      peerId: peerId,
      minWidth: _menuWidth,
      details: <Widget>[
        _MemberDetails(peerId: peerId, nickname: nickname, online: online),
      ],
      builder: (BuildContext context, VoidCallback toggle) => _RowCard(
        onPressed: toggle,
        online: online,
        children: <Widget>[
          Expanded(
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Text(nickname ?? 'Anonymous',
                    overflow: TextOverflow.ellipsis, maxLines: 1),
                ListenableBuilder(
                  listenable: profiles.volumeChanges,
                  builder: (_, __) {
                    final double volume = profiles.volumeOf(peerId);
                    final String notes = <String>[
                      // Tells several members without a name apart.
                      if (nickname == null) truncatePeerId(peerId),
                      if (volume != 0) formatVolume(volume),
                    ].join(' · ');
                    if (notes.isEmpty) return const SizedBox.shrink();
                    return Text(notes,
                        style: hint,
                        overflow: TextOverflow.ellipsis,
                        maxLines: 1);
                  },
                ),
              ],
            ),
          ),
          SizedBox(width: theme.space.base),
          if (online)
            Selector<StatisticsController, int?>(
              selector: (_, StatisticsController statistics) =>
                  statistics.member(peerId)?.latency?.toInt(),
              builder: (_, int? latency, __) =>
                  LatencyLabel(latency: latency, iconSize: 16),
            )
          else
            Text('Offline', style: hint),
          SizedBox(width: theme.space.sm),
          TpIcon(TpIcons.more, size: 16, color: theme.colors.textHint),
        ],
      ),
    );
  }
}

/// The user's own row, with the traffic of the whole room if [showsTraffic].
class RoomSelfRow extends StatelessWidget {
  final bool showsTraffic;

  const RoomSelfRow({super.key, required this.showsTraffic});

  @override
  Widget build(BuildContext context) => _RowCard(
        online: true,
        children: <Widget>[
          const Text('You'),
          if (showsTraffic) ...<Widget>[
            SizedBox(width: context.tp.space.base),
            // Long numbers shrink when large text leaves them no room.
            const Expanded(
              child: FittedBox(
                fit: BoxFit.scaleDown,
                alignment: AlignmentDirectional.centerEnd,
                child: TrafficLabels(iconSize: 16),
              ),
            ),
          ],
        ],
      );
}

/// What was sent and received in the current call or room.
class TrafficLabels extends StatelessWidget {
  final double iconSize;

  const TrafficLabels({super.key, this.iconSize = 24});

  @override
  Widget build(BuildContext context) {
    Widget total(String icon, String semanticLabel,
            String Function(StatisticsController) value) =>
        Row(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            TpIcon(icon, size: iconSize, semanticLabel: semanticLabel),
            SizedBox(width: context.tp.space.xs),
            Selector<StatisticsController, String>(
              selector: (_, StatisticsController statistics) =>
                  value(statistics),
              builder: (BuildContext context, String value, _) =>
                  Text(value, style: context.tp.type.small),
            ),
          ],
        );

    return Row(
      mainAxisSize: MainAxisSize.min,
      children: <Widget>[
        total(TpIcons.upload, 'Upload icon',
            (StatisticsController statistics) => statistics.upload),
        SizedBox(width: context.tp.space.lg),
        total(TpIcons.download, 'Download icon',
            (StatisticsController statistics) => statistics.download),
      ],
    );
  }
}

/// The card of a row, which looks like those of the contacts list.
class _RowCard extends StatelessWidget {
  final bool online;
  final VoidCallback? onPressed;

  /// What follows the avatar.
  final List<Widget> children;

  const _RowCard({
    required this.online,
    required this.children,
    this.onPressed,
  });

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final BorderRadius radius = BorderRadius.circular(theme.radii.lg);
    final bool menuOpen = MenuController.maybeIsOpenOf(context) ?? false;

    Widget card(Set<WidgetState> states) => AnimatedContainer(
          duration: theme.motion.scaled(theme.motion.fast,
              disableAnimations:
                  MediaQuery.maybeDisableAnimationsOf(context) ?? false),
          decoration: contactRowDecoration(theme,
              states: states, live: menuOpen, radius: radius),
          padding: EdgeInsets.symmetric(horizontal: theme.space.base),
          child: Row(
            children: <Widget>[
              Semantics(
                // An offline row says so in text.
                label: online ? 'Online' : null,
                child: _MemberAvatar(online: online),
              ),
              SizedBox(width: theme.space.base),
              Expanded(
                child: DefaultTextStyle.merge(
                  style: TextStyle(
                      color: online
                          ? theme.colors.textPrimary
                          : theme.colors.textHint),
                  child: Row(children: children),
                ),
              ),
            ],
          ),
        );

    if (onPressed == null) return card(const <WidgetState>{});
    return TpPressable.builder(
      onPressed: onPressed,
      borderRadius: radius,
      builder: (_, Set<WidgetState> states, __) => card(states),
    );
  }
}

class _MemberAvatar extends StatelessWidget {
  final bool online;

  const _MemberAvatar({required this.online});

  @override
  Widget build(BuildContext context) {
    final TpColors colors = context.tp.colors;
    return Stack(
      clipBehavior: Clip.none,
      children: <Widget>[
        TpAvatar(
          radius: 14,
          backgroundColor: online ? null : colors.track,
          child: TpIcon(TpIcons.profile,
              size: 18, color: online ? null : colors.textHint),
        ),
        Positioned(
          right: -2,
          bottom: -2,
          child: Container(
            width: 12,
            height: 12,
            decoration: BoxDecoration(
              color: online ? colors.success : colors.offline,
              shape: BoxShape.circle,
              // Cuts the dot out of the avatar.
              border: Border.all(color: colors.bgRaised, width: 2),
            ),
          ),
        ),
      ],
    );
  }
}

/// The part of the menu above its actions, which follows the live values.
class _MemberDetails extends StatelessWidget {
  final String peerId;
  final String? nickname;
  final bool online;

  const _MemberDetails({
    required this.peerId,
    required this.nickname,
    required this.online,
  });

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final ProfilesController profiles = context.read<ProfilesController>();
    final Telepathy telepathy = context.read<Telepathy>();

    return SizedBox(
      width: RoomMemberRow._menuWidth - 2 * theme.space.sm,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          Padding(
            padding: EdgeInsets.symmetric(
                horizontal: _menuInset(theme), vertical: theme.space.sm),
            child: Text(
              nickname ?? 'Anonymous ${truncatePeerId(peerId)}',
              style: theme.type.strong,
              overflow: TextOverflow.ellipsis,
              maxLines: 2,
            ),
          ),
          ListenableBuilder(
            listenable: profiles.volumeChanges,
            builder: (_, __) {
              final double volume = profiles.volumeOf(peerId);
              return TpMenuSlider(
                label: 'Volume',
                semanticLabel: 'Volume of ${nickname ?? 'Anonymous'}',
                value: volume,
                formatValue: formatVolume,
                min: ProfilesController.minPeerVolume,
                max: ProfilesController.maxPeerVolume,
                // Steps of half a decibel.
                divisions: 60,
                // The slider's own rounding leaves 0 slightly off.
                onChanged: (double value) => profiles.setVolumeOf(
                    peerId, (value * 10).round() / 10,
                    telepathy: telepathy),
                onChangeEnd: (_) => unawaited(
                    profiles.saveVolumeOf(peerId, telepathy: telepathy)),
              );
            },
          ),
          if (online) _ConnectionDetails(peerId: peerId),
          const TpMenuDivider(),
        ],
      ),
    );
  }
}

class _ConnectionDetails extends StatelessWidget {
  final String peerId;

  const _ConnectionDetails({required this.peerId});

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final MemberStatistics? member =
        context.select<StatisticsController, MemberStatistics?>(
            (StatisticsController statistics) => statistics.member(peerId));
    final SessionStatus? session =
        context.select<StateController, SessionStatus?>(
            (StateController state) => state.sessions[peerId]);

    return Padding(
      padding: EdgeInsets.fromLTRB(
          _menuInset(theme), 0, _menuInset(theme), theme.space.sm),
      child: DefaultTextStyle.merge(
        style: theme.type.small.copyWith(color: theme.colors.textMuted),
        child: Column(
          children: <Widget>[
            for (final (String label, String value) in <(String, String)>[
              ('Sent', formatBandwidth(member?.uploadBandwidth.toInt())),
              ('Received', formatBandwidth(member?.downloadBandwidth.toInt())),
              if (session is SessionStatus_Connected)
                ('Connection', session.relayed ? 'Relayed' : 'Direct'),
            ])
              Padding(
                padding: EdgeInsets.symmetric(vertical: theme.space.xxs),
                child: Row(
                  children: <Widget>[
                    Expanded(child: Text(label)),
                    Text(value),
                  ],
                ),
              ),
          ],
        ),
      ),
    );
  }
}
