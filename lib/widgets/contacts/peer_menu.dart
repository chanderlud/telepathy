import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/core/formatting.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/widgets/dialogs.dart';
import 'package:telepathy/ui/ui.dart';

/// What the user can do about a person, who need not be a contact.
class PeerMenu extends StatelessWidget {
  final String peerId;

  /// Builds what opens the menu. It calls `toggle` when pressed.
  final Widget Function(BuildContext context, VoidCallback toggle) builder;

  /// Runs once the peer was blocked from this menu.
  final VoidCallback? onBlocked;

  /// What the menu shows above its actions.
  final List<Widget> details;
  final double minWidth;

  const PeerMenu({
    super.key,
    required this.peerId,
    required this.builder,
    this.onBlocked,
    this.details = const <Widget>[],
    this.minWidth = 140,
  });

  @override
  Widget build(BuildContext context) {
    final bool blocked = context
        .watch<ProfilesController>()
        .blockedAmong(<String>[peerId]).isNotEmpty;

    return TpContextMenu(
      minWidth: minWidth,
      menuChildren: <Widget>[
        ...details,
        if (blocked)
          TpMenuItem(
            label: 'Unblock',
            onPressed: () => unawaited(unblockPeers(context, <String>[peerId])),
          )
        else
          TpMenuItem(
            label: 'Block',
            destructive: true,
            onPressed: () => unawaited(_block(context)),
          ),
      ],
      builder: (BuildContext context, MenuController menu, Widget? _) =>
          builder(context, () => menu.isOpen ? menu.close() : menu.open()),
    );
  }

  Future<void> _block(BuildContext context) async {
    if (await _confirmBlock(context, peerId)) onBlocked?.call();
  }
}

/// The nickname of a contact or blocked peer, otherwise a short form of the ID.
String peerLabel(ProfilesController profiles, String peerId) {
  final String nickname = profiles.nicknameOf(peerId)?.trim() ?? '';
  return nickname.isEmpty ? truncatePeerId(peerId) : nickname;
}

/// Asks to block [peerId] and returns whether it was blocked. A call or room
/// with the peer ends.
Future<bool> _confirmBlock(BuildContext context, String peerId) async {
  final ProfilesController profiles = context.read<ProfilesController>();
  final StateController state = context.read<StateController>();
  final Telepathy telepathy = context.read<Telepathy>();
  // Blocking removes the row or room this was opened from.
  final NavigatorState navigator = Navigator.of(context, rootNavigator: true);
  final String blockedId = profiles.canonicalPeerId(peerId);
  final String name = peerLabel(profiles, peerId);

  bool sharesCall() => state.callPeerIds
      .any((String id) => profiles.canonicalPeerId(id) == blockedId);

  final bool confirmed = await _confirm(
    context,
    title: 'Block $name?',
    message: 'They can no longer call or message you, and you cannot join '
        'rooms that include them.'
        '${profiles.contactWithPeerId(blockedId) == null ? '' : ' This also deletes the contact.'}'
        '${sharesCall() ? ' Your current call will end.' : ''}',
    action: 'Block',
    variant: TpButtonVariant.danger,
  );
  if (!confirmed) return false;

  // The backend ends the call without an event, as after a hang-up.
  final bool ending = sharesCall() && state.beginCallEnding();
  if (ending) {
    outgoingSoundHandle?.cancel();
    state.cancelCurrentStartOperation();
  }
  try {
    await profiles.blockPeer(peerId, telepathy: telepathy);
  } catch (error) {
    DebugConsole.warn('block of $blockedId failed: $error');
    if (navigator.mounted) {
      showErrorDialog(navigator.context, 'Block not saved',
          '$name may be able to reach you again after Telepathy restarts.');
    }
  } finally {
    // A call from the peer can be accepted while the block is on its way.
    if (ending || sharesCall()) state.endOfCall();
  }
  return true;
}

/// Offers to unblock the blocked ones of [peerIds] and returns whether none is
/// blocked any more. [purpose] ends the sentence "Unblock them to".
Future<bool> unblockPeers(
  BuildContext context,
  Iterable<String> peerIds, {
  String? purpose,
}) async {
  final ProfilesController profiles = context.read<ProfilesController>();
  final Telepathy telepathy = context.read<Telepathy>();
  final NavigatorState navigator = Navigator.of(context, rootNavigator: true);
  final List<String> blocked = profiles.blockedAmong(peerIds);
  if (blocked.isEmpty) return true;

  final String names =
      blocked.map((String id) => peerLabel(profiles, id)).join(', ');
  final bool confirmed = await _confirm(
    context,
    title: 'Unblock $names?',
    message: purpose == null
        ? 'You can add them again, and join rooms that include them.'
        : 'You blocked $names. Unblock them to $purpose.',
    action: 'Unblock',
  );
  if (!confirmed) return false;

  try {
    for (final String peerId in blocked) {
      await profiles.unblockPeer(peerId, telepathy: telepathy);
    }
  } catch (error) {
    DebugConsole.warn('unblock of $blocked failed: $error');
    if (navigator.mounted) {
      showErrorDialog(navigator.context, 'Unblock not saved',
          '$names may be blocked again after Telepathy restarts.');
    }
    return false;
  }
  return true;
}

Future<bool> _confirm(
  BuildContext context, {
  required String title,
  required String message,
  required String action,
  TpButtonVariant variant = TpButtonVariant.primary,
}) async {
  return await showTpDialog<bool>(
        context: context,
        builder: (BuildContext dialogContext) => TpDialog(
          title: Text(title),
          content: Text(message),
          actions: <Widget>[
            TpButton(
              label: 'Cancel',
              variant: TpButtonVariant.ghost,
              onPressed: () => Navigator.pop(dialogContext, false),
            ),
            TpButton(
              label: action,
              variant: variant,
              onPressed: () => Navigator.pop(dialogContext, true),
            ),
          ],
        ),
      ) ??
      false;
}
