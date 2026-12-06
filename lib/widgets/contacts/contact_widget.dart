// TextInput is still built on Material's TextField, which needs a Material
// ancestor inside the dialog.
// TODO(text-components): drop this import once TpTextField lands.
// ignore: deprecated_member_use
import 'package:flutter/material.dart' show Material, MaterialType;
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/widgets/common/index.dart';
import 'package:telepathy/core/rust/types.dart';

import 'call_start_lifecycle.dart';
import 'package:telepathy/ui/ui.dart';

/// A widget which displays a single contact.
class ContactWidget extends StatefulWidget {
  final Contact contact;

  const ContactWidget({super.key, required this.contact});

  @override
  State<StatefulWidget> createState() => ContactWidgetState();
}

class ContactWidgetState extends State<ContactWidget> {
  late TextEditingController _nicknameInput;

  @override
  void initState() {
    super.initState();
    _nicknameInput = TextEditingController(text: widget.contact.nickname());
  }

  @override
  void didUpdateWidget(ContactWidget oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.contact != oldWidget.contact) {
      _nicknameInput.text = widget.contact.nickname();
    }
  }

  @override
  void dispose() {
    _nicknameInput.dispose();
    super.dispose();
  }

  /// Whether the contact is the active or pending call target. Call targets
  /// cannot be renamed or deleted until the call lifecycle returns to idle.
  bool _isCallTarget(StateController stateController) =>
      stateController.isActiveContact(widget.contact) ||
      stateController.pendingContact?.id() == widget.contact.id();

  Future<void> _showEditDialog(BuildContext context) {
    final stateController = context.read<StateController>();
    final telepathy = context.read<Telepathy>();
    final profilesController = context.read<ProfilesController>();
    double contactOutputVolume = widget.contact.outputVolume();

    return showTpDialog(
      barrierDismissible: false,
      context: context,
      builder: (BuildContext dialogContext) {
        return StatefulBuilder(
            builder: (BuildContext context, StateSetter setDialogState) {
          return TpDialog(
            semanticLabel: 'Edit Contact',
            title: Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [
                const Text('Edit Contact'),
                TpIconButton(
                  onPressed: () async {
                    // Lifecycle-lock: deleting a pending target would
                    // remove the only frontend hangup control while the
                    // backend start request is still in flight. The
                    // target must remain editable-only after the
                    // lifecycle returns to idle, matching the active
                    // target gate.
                    if (!_isCallTarget(stateController)) {
                      final bool confirm = await _confirmDelete(context);

                      if (confirm) {
                        profilesController.removeContact(widget.contact);
                        telepathy.stopSession(contact: widget.contact);
                        profilesController.saveContacts();
                      }

                      if (context.mounted) {
                        Navigator.pop(context);
                      }
                    } else {
                      showErrorDialog(
                          context,
                          'Warning',
                          stateController.isActiveContact(widget.contact)
                              ? 'Cannot delete a contact while in an active call'
                              : 'Cannot delete a contact while a call is being placed');
                    }
                  },
                  icon: const TpIcon(TpIcons.trash,
                      semanticLabel: 'Delete contact icon'),
                ),
              ],
            ),
            // TODO(text-components): remove once TpTextField/TpSelect land
            content: Material(
              type: MaterialType.transparency,
              textStyle: DefaultTextStyle.of(context).style,
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  TextInput(
                      enabled: !_isCallTarget(stateController),
                      controller: _nicknameInput,
                      labelText: 'Nickname',
                      onChanged: (value) {
                        widget.contact.setNickname(nickname: value);
                      }),
                  const SizedBox(height: 20),
                  Text('Output Volume', style: context.tp.type.large),
                  TpSlider(
                      value: contactOutputVolume,
                      semanticLabel: 'Output volume',
                      onChanged: (value) {
                        setDialogState(() {
                          contactOutputVolume = value;
                        });
                        widget.contact.setOutputVolume(decibel: value);
                        telepathy.setContactOutputVolume(
                          contact: widget.contact,
                        );
                      },
                      onChangeEnd: (_) {
                        profilesController.saveContacts();
                      },
                      min: -15,
                      max: 15,
                      label: '${contactOutputVolume.toStringAsFixed(2)} db'),
                ],
              ),
            ),
            actions: [
              TpButton(
                label: 'Save',
                onPressed: () {
                  profilesController.saveContacts();
                  Navigator.pop(context);
                },
              ),
            ],
          );
        });
      },
    );
  }

  Future<bool> _confirmDelete(BuildContext context) async {
    return await showTpDialog<bool>(
          context: context,
          builder: (BuildContext dialogContext) {
            return TpDialog(
              title: const Text('Warning'),
              content:
                  const Text('Are you sure you want to delete this contact?'),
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

  @override
  Widget build(BuildContext context) {
    final stateController = context.watch<StateController>();
    final telepathy = context.read<Telepathy>();
    final player = context.read<SoundPlayer>();
    final theme = context.tp;

    bool active = stateController.isActiveContact(widget.contact);
    bool pending = stateController.pendingContact?.id() == widget.contact.id();
    SessionStatus status = stateController.sessionStatus(widget.contact);
    bool online = status is SessionStatus_Connected;
    bool connecting = status is SessionStatus_Connecting;
    bool inactive = status is SessionStatus_Inactive;
    final connectedStatus = online ? status : null;
    final BorderRadius radius = BorderRadius.circular(theme.radii.lg);

    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 3),
      child: TpPressable.builder(
        onPressed: () => _showEditDialog(context),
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
                    : TpIcons.profile),
              ),
              const SizedBox(width: 10),
              // The nickname is the row's slack absorber (replacing the old
              // Spacer): the tight Expanded slot keeps the buttons flush
              // right, while the left-aligned text inside keeps its natural
              // width and only ellipsizes when the row gets narrow.
              Expanded(
                child: Text(widget.contact.nickname(),
                    style: theme.type.large,
                    overflow: TextOverflow.ellipsis,
                    maxLines: 1),
              ),
              if (inactive) ...[
                TpIconButton(
                    onPressed: () {
                      telepathy.startSession(contact: widget.contact);
                    },
                    icon: const TpIcon(TpIcons.restart,
                        semanticLabel: 'Retry the session initiation')),
                const SizedBox(width: 4)
              ],
              if (connecting) ...[
                const TpSpinner(
                    size: 20, strokeWidth: 3, semanticLabel: 'Connecting'),
                const SizedBox(width: 10)
              ],
              if (!online && !connecting)
                const Padding(
                    padding: EdgeInsets.only(left: 7, right: 10),
                    child: TpIcon(
                      TpIcons.offline,
                      semanticLabel: 'Offline icon',
                      size: 26,
                    )),
              if (online && connectedStatus != null)
                // Status group: a tight slot whose end-aligned contents hug
                // the call button; the address ellipsizes inside when space
                // runs out. Tight is required — a loose slot underfills and
                // the button ends up floating mid-row.
                Expanded(
                  child: Row(
                    mainAxisAlignment: MainAxisAlignment.end,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(connectedStatus.relayed ? 'relayed' : 'direct'),
                      const SizedBox(width: 5),
                      Flexible(
                        fit: FlexFit.loose,
                        child: Text(connectedStatus.remoteAddress,
                            overflow: TextOverflow.ellipsis, maxLines: 1),
                      ),
                    ],
                  ),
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
              if (!active && !pending && online)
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
                    // and the `callState` gate observe the same contact the
                    // user clicked, even if the widget is rebuilt against a
                    // different contact while `startCall` is still resolving.
                    final Contact target = widget.contact;
                    final operation = telepathy.newStartOperation();
                    stateController.setStatus('Connecting');
                    final attempt =
                        stateController.setPendingContact(target, operation);

                    await runOutgoingCallStartLifecycle(
                      context: context,
                      stateController: stateController,
                      player: player,
                      attempt: attempt,
                      startRequest: () => telepathy.startCall(
                        contact: target,
                        operation: operation,
                      ),
                    );
                  },
                )
            ],
          ),
        ),
      ),
    );
  }
}
