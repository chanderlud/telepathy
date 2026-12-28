import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/format_utils.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/contacts/peer_menu.dart';

/// The peers the active profile blocked.
class BlockedPeersSettings extends StatelessWidget {
  const BlockedPeersSettings({super.key});

  @override
  Widget build(BuildContext context) {
    final profilesController = context.watch<ProfilesController>();
    final theme = context.tp;
    final List<String> peerIds = profilesController.blocked.keys.toList();

    if (peerIds.isEmpty) {
      return Text(
        'You have not blocked anyone in this profile.',
        style: TextStyle(color: theme.colors.textMuted),
      );
    }

    return TpSurface(
      padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 8),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          for (final String peerId in peerIds)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 6),
              child: Row(
                children: <Widget>[
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        Text(
                          profilesController.nicknameOf(peerId) ?? 'Anonymous',
                          style: theme.type.large,
                          overflow: TextOverflow.ellipsis,
                          maxLines: 1,
                        ),
                        Text(
                          truncatePeerId(peerId),
                          style: theme.type.caption
                              .copyWith(color: theme.colors.textMuted),
                        ),
                      ],
                    ),
                  ),
                  const SizedBox(width: 12),
                  TpButton(
                    label: 'Unblock',
                    onPressed: () =>
                        unawaited(unblockPeers(context, <String>[peerId])),
                  ),
                ],
              ),
            ),
        ],
      ),
    );
  }
}
