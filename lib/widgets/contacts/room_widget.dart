// TextInput is still built on Material's TextField, which needs a Material
// ancestor inside the dialog.
// TODO(text-components): drop this import once TpTextField lands.
// ignore: deprecated_member_use
import 'package:flutter/material.dart' show Material, MaterialType;
import 'package:flutter/services.dart' hide TextInput;
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/widgets/call/room_details_widget.dart';
import 'package:telepathy/widgets/common/index.dart';

import 'call_start_lifecycle.dart';
import 'package:telepathy/ui/ui.dart';

class RoomWidget extends StatefulWidget {
  final Room room;

  const RoomWidget({
    super.key,
    required this.room,
  });

  @override
  State<StatefulWidget> createState() => RoomWidgetState();
}

class RoomWidgetState extends State<RoomWidget> {
  late TextEditingController _nicknameInput;

  @override
  void initState() {
    super.initState();
    _nicknameInput = TextEditingController(text: widget.room.nickname);
  }

  @override
  void didUpdateWidget(RoomWidget oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.room != oldWidget.room) {
      _nicknameInput.text = widget.room.nickname;
    }
  }

  @override
  void dispose() {
    _nicknameInput.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final stateController = context.watch<StateController>();
    final telepathy = context.read<Telepathy>();
    final profilesController = context.read<ProfilesController>();
    final player = context.read<SoundPlayer>();
    final active = stateController.isActiveRoom(widget.room);
    final pending = stateController.pendingRoom?.id == widget.room.id;
    final theme = context.tp;
    final BorderRadius radius = BorderRadius.circular(theme.radii.lg);

    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 3),
      child: TpPressable.builder(
        onPressed: () => _showEditDialog(
          context,
          stateController: stateController,
          profilesController: profilesController,
        ),
        borderRadius: radius,
        builder: (BuildContext context, Set<WidgetState> states, _) =>
            Container(
          decoration: BoxDecoration(
            color: theme.colors.bgPanel,
            borderRadius: radius,
          ),
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6.5),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              // Hovering the row swaps the avatar for the edit icon.
              TpAvatar(
                radius: 17,
                child: TpIcon(states.contains(WidgetState.hovered)
                    ? TpIcons.edit
                    : TpIcons.group),
              ),
              const SizedBox(width: 10),
              // Slack absorber, same pattern as ContactWidget: tight slot
              // keeps the buttons flush right, text ellipsizes when narrow.
              Expanded(
                child: Text(widget.room.nickname,
                    style: theme.type.large,
                    overflow: TextOverflow.ellipsis,
                    maxLines: 1),
              ),
              TpIconButton(
                density: TpDensity.comfortable,
                icon: const TpIcon(
                  TpIcons.copy,
                  semanticLabel: 'Copy room details icon',
                  size: 28,
                ),
                onPressed: () async {
                  try {
                    final roomDetailsString = widget.room.toShareableFormat();
                    await Clipboard.setData(
                        ClipboardData(text: roomDetailsString));
                    if (!context.mounted) return;
                    TpToast.show(
                      context,
                      'Room details copied',
                      duration: const Duration(seconds: 1),
                    );
                  } catch (_) {
                    if (!context.mounted) return;
                    showErrorDialog(context, 'Copy failed',
                        'Failed to copy room details to clipboard');
                  }
                },
              ),
              if (active || pending)
                TpIconButton(
                  density: TpDensity.comfortable,
                  icon: const TpIcon(
                    TpIcons.phoneOff,
                    semanticLabel: 'End call icon',
                    size: 32,
                  ),
                  onPressed: () async {
                    outgoingSoundHandle?.cancel();
                    stateController.cancelCurrentStartOperation();
                    if (!stateController.beginCallEnding()) return;
                    await telepathy.endCall();
                    stateController.endOfCall();

                    List<int> bytes = await readSeaBytes('call_ended');
                    otherSoundHandle = await playSoundEffect(
                      player: player,
                      bytes: bytes,
                      sound: 'call-ended',
                    );
                  },
                ),
              if (!active && !pending)
                TpIconButton(
                  density: TpDensity.comfortable,
                  icon: const TpIcon(
                    TpIcons.phone,
                    semanticLabel: 'Call icon',
                    size: 32,
                  ),
                  onPressed: () async {
                    if (stateController.hasLiveCall) {
                      showErrorDialog(context, 'Call failed',
                          'There is a call already active');
                      return;
                    } else if (stateController.inAudioTest) {
                      showErrorDialog(context, 'Call failed',
                          'Cannot make a call while in an audio test');
                      return;
                    } else if (stateController.callEndedRecently) {
                      // if the call button is pressed right after a call ended, we assume the user did not want to make a call
                      return;
                    }

                    // Capture the target before any await so the continuation
                    // and the `callState` gate observe the same room the user
                    // clicked, even if the widget is rebuilt against a
                    // different room while `joinRoom` is still resolving.
                    final Room target = widget.room;
                    final operation = telepathy.newStartOperation();
                    stateController.setStatus('Connecting');
                    final attempt =
                        stateController.setPendingRoom(target, operation);

                    await runOutgoingCallStartLifecycle(
                      context: context,
                      stateController: stateController,
                      player: player,
                      attempt: attempt,
                      startRequest: () => telepathy.joinRoom(
                        memberStrings: target.peerIds,
                        operation: operation,
                      ),
                      onStartAccepted: target.online.clear,
                    );
                  },
                )
            ],
          ),
        ),
      ),
    );
  }

  Future<void> _showEditDialog(
    BuildContext context, {
    required StateController stateController,
    required ProfilesController profilesController,
  }) {
    return showTpDialog(
      barrierDismissible: false,
      context: context,
      builder: (BuildContext dialogContext) {
        return TpDialog(
          semanticLabel: 'Edit Room',
          title: Row(
            mainAxisAlignment: MainAxisAlignment.spaceBetween,
            children: [
              const Text('Edit Room'),
              TpIconButton(
                onPressed: () async {
                  // Lifecycle-lock: deleting a pending room would remove the
                  // only frontend hangup control while the backend join is
                  // still in flight. The target must remain until the
                  // lifecycle returns to idle, matching the active target
                  // gate.
                  final bool isCallTarget =
                      stateController.isActiveRoom(widget.room) ||
                          stateController.pendingRoom?.id == widget.room.id;
                  if (!isCallTarget) {
                    bool confirm = await _confirmDelete(dialogContext);
                    if (confirm) {
                      profilesController.removeRoom(widget.room);
                    }
                    if (dialogContext.mounted) {
                      Navigator.pop(dialogContext);
                    }
                  } else {
                    showErrorDialog(
                      dialogContext,
                      'Warning',
                      stateController.isActiveRoom(widget.room)
                          ? 'Cannot delete a room while in an active call'
                          : 'Cannot delete a room while a call is being placed',
                    );
                  }
                },
                icon: const TpIcon(TpIcons.trash,
                    semanticLabel: 'Delete room icon'),
              ),
            ],
          ),
          // TODO(text-components): remove once TpTextField/TpSelect land
          content: Material(
            type: MaterialType.transparency,
            textStyle: DefaultTextStyle.of(dialogContext).style,
            // Sized in 56 px steps like the SimpleDialog this replaced. Wrap
            // reports an intrinsic width without its spacing, so without the
            // rounding the member chips wrap onto a second line early.
            child: IntrinsicWidth(
              stepWidth: 56,
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  TextInput(
                      enabled: !(stateController.isActiveRoom(widget.room) ||
                          stateController.pendingRoom?.id == widget.room.id),
                      controller: _nicknameInput,
                      labelText: 'Nickname'),
                  const SizedBox(height: 16),
                  Text('${widget.room.peerIds.length} members',
                      style: dialogContext.tp.type.caption
                          .copyWith(color: dialogContext.tp.colors.textMuted)),
                  const SizedBox(height: 8),
                  Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    children: [
                      for (final String peerId in widget.room.peerIds)
                        // No status dots here: online state from sessions is a
                        // guess for anonymous members, so the edit dialog shows
                        // names only. The active room panel owns status display.
                        MemberStatusChip(
                          name: _memberName(profilesController, peerId),
                        ),
                    ],
                  ),
                ],
              ),
            ),
          ),
          actions: [
            TpButton(
              label: 'Save',
              onPressed: () {
                final bool isCallTarget =
                    stateController.isActiveRoom(widget.room) ||
                        stateController.pendingRoom?.id == widget.room.id;
                if (isCallTarget) {
                  showErrorDialog(
                    dialogContext,
                    'Warning',
                    stateController.isActiveRoom(widget.room)
                        ? 'Cannot rename a room while in an active call'
                        : 'Cannot rename a room while a call is being placed',
                  );
                  return;
                }

                setState(() {
                  widget.room.nickname = _nicknameInput.text;
                });
                profilesController.saveRooms();
                Navigator.pop(dialogContext);
              },
            ),
          ],
        );
      },
    );
  }

  String _memberName(ProfilesController profilesController, String peerId) {
    if (peerId == profilesController.peerId) return 'You';
    return profilesController.contacts[peerId]?.nickname() ?? 'Anonymous';
  }

  Future<bool> _confirmDelete(BuildContext context) async {
    return await showTpDialog<bool>(
          context: context,
          builder: (BuildContext dialogContext) {
            return TpDialog(
              title: const Text('Warning'),
              content: const Text('Are you sure you want to delete this room?'),
              actions: [
                TpButton(
                  label: 'Cancel',
                  variant: TpButtonVariant.ghost,
                  onPressed: () => Navigator.pop(dialogContext, false),
                ),
                TpButton(
                  label: 'Delete',
                  variant: TpButtonVariant.danger,
                  onPressed: () => Navigator.pop(dialogContext, true),
                ),
              ],
            );
          },
        ) ??
        false;
  }
}
