import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/flutter.dart';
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

  /// True from opening the picture picker until the picked file is saved
  /// or refused. The picture buttons are disabled meanwhile.
  bool _choosingPicture = false;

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

  /// Explains why the contact cannot be deleted while it is a call target.
  void _showDeleteLockedError(
      BuildContext context, StateController stateController) {
    showErrorDialog(
        context,
        'Warning',
        stateController.isActiveContact(widget.contact)
            ? 'Cannot delete a contact while in an active call'
            : 'Cannot delete a contact while a call is being placed');
  }

  Future<void> _showEditDialog(BuildContext context) async {
    final stateController = context.read<StateController>();
    final telepathy = context.read<Telepathy>();
    final profilesController = context.read<ProfilesController>();
    double contactOutputVolume = widget.contact.outputVolume();

    // Nickname and volume edits apply as they are made, so Esc and a click
    // outside close the dialog like Save does; the edits are saved below
    // however the dialog closes.
    await showTpDialog<void>(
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
                        // The lock is checked again because the confirmation
                        // stays open for as long as the user likes: a call
                        // from this contact can be accepted above it in the
                        // meantime, and deleting then would stop the session
                        // carrying that call.
                        if (_isCallTarget(stateController)) {
                          if (context.mounted) {
                            _showDeleteLockedError(context, stateController);
                          }
                          return;
                        }

                        profilesController.removeContact(widget.contact);
                        telepathy.stopSession(contact: widget.contact);
                        profilesController.saveContacts();
                        // Cancelling the confirmation keeps editing.
                        if (context.mounted) {
                          Navigator.pop(context);
                        }
                      }
                    } else {
                      _showDeleteLockedError(context, stateController);
                    }
                  },
                  icon: const TpIcon(TpIcons.trash,
                      semanticLabel: 'Delete contact icon'),
                ),
              ],
            ),
            content: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                _pictureEditor(context, setDialogState),
                const SizedBox(height: 20),
                // The lock follows the call state: a call from this contact
                // can be accepted above the open editor, and a contact on
                // a call keeps its name.
                Consumer<StateController>(
                  builder: (BuildContext context, StateController state, _) =>
                      TpTextField(
                    enabled: !_isCallTarget(state),
                    controller: _nicknameInput,
                    label: 'Nickname',
                    onChanged: (String value) {
                      if (_isCallTarget(state)) return;
                      widget.contact.setNickname(nickname: value);
                    },
                  ),
                ),
                const SizedBox(height: 20),
                const Text('Output Volume', style: TextStyle(fontSize: 15)),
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
            actions: [
              TpButton(
                label: 'Save',
                onPressed: () => Navigator.pop(context),
              ),
            ],
          );
        });
      },
    );
    profilesController.saveContacts();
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

  /// Lets the user pick an image file and saves it, cropped and scaled, as
  /// this contact's picture. [context] belongs to the edit dialog and
  /// [setDialogState] rebuilds it.
  Future<void> _choosePicture(
      BuildContext context, StateSetter setDialogState) async {
    final ProfilesController profilesController =
        context.read<ProfilesController>();
    setDialogState(() => _choosingPicture = true);
    try {
      final PlatformFile? file = await FilePicker.pickFile(
        dialogTitle: 'Choose a picture for ${widget.contact.nickname()}',
        type: FileType.image,
      );
      if (file == null) return;
      final int? length = await file.length();
      if (length != null && length > maxContactPictureFileBytes) {
        throw ContactPictureException.tooLarge;
      }
      final picture = await prepareContactPicture(await file.readAsBytes());
      // A contact deleted while the picker was open is skipped here.
      await profilesController.setContactPicture(widget.contact, picture);
    } on ContactPictureException catch (error) {
      if (context.mounted) {
        showErrorDialog(context, 'Picture not changed', error.message);
      }
    } catch (error, stackTrace) {
      DebugConsole.warn('contact picture failed: $error\n$stackTrace');
      if (context.mounted) {
        showErrorDialog(context, 'Picture not changed',
            'Telepathy could not open or save that picture.');
      }
    } finally {
      if (context.mounted) {
        setDialogState(() => _choosingPicture = false);
      } else {
        _choosingPicture = false;
      }
    }
  }

  /// Clears this contact's picture. A failed save keeps the picture and
  /// says so.
  Future<void> _removePicture(BuildContext context) async {
    try {
      await context
          .read<ProfilesController>()
          .setContactPicture(widget.contact, null);
    } catch (error, stackTrace) {
      DebugConsole.warn('removing contact picture failed: $error\n$stackTrace');
      if (context.mounted) {
        showErrorDialog(context, 'Picture not removed',
            'Telepathy could not save the change. Try again.');
      }
    }
  }

  /// The contact's picture with buttons to choose, change or remove it.
  Widget _pictureEditor(BuildContext context, StateSetter setDialogState) {
    return Selector<ProfilesController, Uint8List?>(
      selector: (_, ProfilesController profiles) =>
          profiles.contactPicture(widget.contact.id()),
      builder: (BuildContext context, Uint8List? picture, _) {
        return Row(
          children: [
            Semantics(
              image: true,
              label: picture == null ? 'No contact picture' : 'Contact picture',
              child: TpAvatar(
                radius: 32,
                image: picture == null ? null : MemoryImage(picture),
                child: picture == null
                    ? const TpIcon(TpIcons.profile, size: 36)
                    : null,
              ),
            ),
            const SizedBox(width: 16),
            Expanded(
              child: Wrap(
                spacing: 8,
                runSpacing: 8,
                children: [
                  TpButton(
                    label:
                        picture == null ? 'Choose Picture' : 'Change Picture',
                    variant: TpButtonVariant.ghost,
                    onPressed: _choosingPicture
                        ? null
                        : () => _choosePicture(context, setDialogState),
                  ),
                  if (picture != null)
                    TpButton(
                      label: 'Remove Picture',
                      variant: TpButtonVariant.ghost,
                      onPressed: _choosingPicture
                          ? null
                          : () => _removePicture(context),
                    ),
                ],
              ),
            ),
          ],
        );
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    final stateController = context.watch<StateController>();
    final telepathy = context.read<Telepathy>();
    final player = context.read<SoundPlayer>();
    final theme = context.tp;
    final Uint8List? picture = context.select<ProfilesController, Uint8List?>(
        (ProfilesController profiles) =>
            profiles.contactPicture(widget.contact.id()));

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
              // Hovering the row shows the edit icon in the avatar, over
              // the contact's picture when it has one.
              TpAvatar(
                radius: 17,
                image: picture == null ? null : MemoryImage(picture),
                child: states.contains(WidgetState.hovered)
                    ? const TpIcon(TpIcons.edit)
                    : picture == null
                        ? const TpIcon(TpIcons.profile)
                        : null,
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
