import 'dart:async';

import 'package:collection/collection.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/dialog_utils.dart';
import 'package:telepathy/core/utils/room_format_utils.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';

/// Opens the add contact / add room flow.
Future<void> showAddEntryDialog(BuildContext context) {
  return showTpDialog(
    context: context,
    builder: (BuildContext context) => const AddEntryDialog(),
  );
}

enum _AddEntryView { chooser, contact, room }

/// A dialog which guides the user through adding a contact or a room.
///
/// The flow starts at a chooser with one card per entry type, then swaps to
/// the matching form. Both forms validate inline (no modal error popups) and
/// offer a way back to the chooser.
class AddEntryDialog extends StatefulWidget {
  const AddEntryDialog({super.key});

  @override
  State<AddEntryDialog> createState() => _AddEntryDialogState();
}

class _AddEntryDialogState extends State<AddEntryDialog> {
  _AddEntryView _view = _AddEntryView.chooser;

  /// Width of the cards and forms inside the dialog's padding.
  static const double _contentWidth = 340;

  @override
  Widget build(BuildContext context) {
    final Widget body = switch (_view) {
      _AddEntryView.chooser => _Chooser(
          onContact: () => setState(() => _view = _AddEntryView.contact),
          onRoom: () => setState(() => _view = _AddEntryView.room),
        ),
      _AddEntryView.contact => const _AddContactForm(),
      _AddEntryView.room => const _AddRoomForm(),
    };
    final String title = switch (_view) {
      _AddEntryView.chooser => 'Add New',
      _AddEntryView.contact => 'Add Contact',
      _AddEntryView.room => 'Add Room',
    };

    return TpDialog(
      width: _contentWidth + 2 * context.tp.space.xxl,
      semanticLabel: title,
      title: _DialogHeader(
        title: title,
        onBack: _view == _AddEntryView.chooser
            ? null
            : () => setState(() => _view = _AddEntryView.chooser),
      ),
      content: body,
    );
  }
}

class _DialogHeader extends StatelessWidget {
  final String title;
  final VoidCallback? onBack;

  const _DialogHeader({required this.title, this.onBack});

  @override
  Widget build(BuildContext context) {
    return Row(
      children: [
        if (onBack != null) ...[
          SizedBox.square(
            dimension: 32,
            child: TpIconButton(
              onPressed: onBack,
              padding: EdgeInsets.zero,
              constraints: const BoxConstraints.tightFor(width: 32, height: 32),
              icon: const TpIcon(TpIcons.back, size: 22),
              tooltip: 'Back',
            ),
          ),
          const SizedBox(width: 8),
        ],
        Text(title),
      ],
    );
  }
}

/// The first step: pick between adding a contact or a room.
class _Chooser extends StatelessWidget {
  final VoidCallback onContact;
  final VoidCallback onRoom;

  const _Chooser({required this.onContact, required this.onRoom});

  @override
  Widget build(BuildContext context) {
    // Both cards take the height of the taller one, so enlarged text grows
    // them alike.
    return IntrinsicHeight(
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Expanded(
            child: _OptionCard(
              icon: TpIcons.profile,
              title: 'Contact',
              description: 'Call one person directly',
              onTap: onContact,
            ),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: _OptionCard(
              icon: TpIcons.group,
              title: 'Room',
              description: 'Group call with several peers',
              onTap: onRoom,
            ),
          ),
        ],
      ),
    );
  }
}

class _OptionCard extends StatelessWidget {
  final String icon;
  final String title;
  final String description;
  final VoidCallback onTap;

  const _OptionCard({
    required this.icon,
    required this.title,
    required this.description,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final colors = theme.colors;
    final BorderRadius radius = BorderRadius.circular(theme.radii.lg);
    final Duration duration = theme.motion.scaled(theme.motion.fast,
        disableAnimations:
            MediaQuery.maybeDisableAnimationsOf(context) ?? false);

    return TpPressable.builder(
      onPressed: onTap,
      borderRadius: radius,
      builder: (BuildContext context, Set<WidgetState> states, _) =>
          AnimatedContainer(
        duration: duration,
        // 164 px at the default text size; taller when the text needs it.
        constraints: const BoxConstraints(minHeight: 164),
        padding: const EdgeInsets.symmetric(vertical: 20, horizontal: 12),
        decoration: BoxDecoration(
          color: colors.bgRaised,
          borderRadius: radius,
          border: Border.all(
            color: states.contains(WidgetState.hovered)
                ? colors.accent
                : colors.borderDefault,
            width: 1.5,
          ),
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            TpAvatar(radius: 22, child: TpIcon(icon, size: 26)),
            const SizedBox(height: 12),
            Text(title, style: theme.type.large),
            const SizedBox(height: 4),
            Text(
              description,
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 12, color: colors.textMuted),
            ),
          ],
        ),
      ),
    );
  }
}

/// Inline (non-modal) error line used by both forms.
class _ErrorLine extends StatelessWidget {
  final String message;

  const _ErrorLine(this.message);

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(top: 10),
      child: Text(
        message,
        style: context.tp.type.caption
            .copyWith(color: context.tp.colors.dangerText),
      ),
    );
  }
}

/// The add-contact form: nickname plus a single peer id.
class _AddContactForm extends StatefulWidget {
  const _AddContactForm();

  @override
  State<_AddContactForm> createState() => _AddContactFormState();
}

class _AddContactFormState extends State<_AddContactForm> {
  final TextEditingController _nicknameInput = TextEditingController();
  final TextEditingController _peerIdInput = TextEditingController();
  final FocusNode _nicknameFocusNode = FocusNode();
  String? _error;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _nicknameFocusNode.requestFocus();
    });
  }

  @override
  void dispose() {
    _nicknameInput.dispose();
    _peerIdInput.dispose();
    _nicknameFocusNode.dispose();
    super.dispose();
  }

  Future<void> _pastePeerId() async {
    final String? text = (await Clipboard.getData(Clipboard.kTextPlain))?.text;
    if (text == null || text.trim().isEmpty) return;
    _peerIdInput.text = text.trim();
    setState(() => _error = null);
  }

  void _submit(ProfilesController profilesController, Telepathy telepathy) {
    final String nickname = _nicknameInput.text.trim();
    final String peerId = _peerIdInput.text.trim();

    if (profilesController.contacts.values.any((c) => c.peerId() == peerId)) {
      setState(() => _error = 'A contact for this peer ID already exists');
      return;
    } else if (profilesController.peerId == peerId) {
      setState(() => _error = 'You cannot add yourself as a contact');
      return;
    }

    final Contact contact;
    try {
      contact =
          profilesController.addContact(nickname, peerId, telepathy: telepathy);
    } on DartError {
      setState(() => _error = 'Invalid peer ID');
      return;
    }

    final navigator = Navigator.of(context);
    navigator.pop();
    unawaited(reportBackendError(
      navigator.context,
      'Session failed',
      () => telepathy.startSession(contact: contact),
    ));
  }

  @override
  Widget build(BuildContext context) {
    final telepathy = context.read<Telepathy>();
    final profilesController = context.read<ProfilesController>();

    final bool canSubmit = _nicknameInput.text.trim().isNotEmpty &&
        _peerIdInput.text.trim().isNotEmpty;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        TpTextField(
          controller: _nicknameInput,
          label: 'Nickname',
          focusNode: _nicknameFocusNode,
          onChanged: (_) => setState(() => _error = null),
          onSubmitted: (_) {
            if (canSubmit) _submit(profilesController, telepathy);
          },
        ),
        const SizedBox(height: 14),
        Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Expanded(
              child: TpTextField(
                controller: _peerIdInput,
                label: 'Peer ID',
                hint: 'string encoded peer ID',
                onChanged: (_) => setState(() => _error = null),
                onSubmitted: (_) {
                  if (canSubmit) _submit(profilesController, telepathy);
                },
              ),
            ),
            const SizedBox(width: 8),
            TpIconButton(
              onPressed: _pastePeerId,
              icon: const TpIcon(TpIcons.copy, semanticLabel: 'Paste peer ID'),
              tooltip: 'Paste from clipboard',
            ),
          ],
        ),
        if (_error != null) _ErrorLine(_error!),
        const SizedBox(height: 18),
        Center(
          child: TpButton(
            label: 'Add Contact',
            onPressed:
                canSubmit ? () => _submit(profilesController, telepathy) : null,
          ),
        ),
      ],
    );
  }
}

/// The add-room form: nickname plus a list of member peer ids, built from
/// typed ids, known contacts, or pasted room details.
class _AddRoomForm extends StatefulWidget {
  const _AddRoomForm();

  @override
  State<_AddRoomForm> createState() => _AddRoomFormState();
}

class _AddRoomFormState extends State<_AddRoomForm> {
  final TextEditingController _nicknameInput = TextEditingController();
  final TextEditingController _peerIdInput = TextEditingController();
  final FocusNode _nicknameFocusNode = FocusNode();
  final List<String> _peerIds = [];
  String? selectedPeer;
  String? _error;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _nicknameFocusNode.requestFocus();
    });
  }

  @override
  void dispose() {
    _nicknameInput.dispose();
    _peerIdInput.dispose();
    _nicknameFocusNode.dispose();
    super.dispose();
  }

  static const String _tooManyMembers =
      'A room can have at most ${Room.maxMembers} members, including you';
  static const String _nameTooLong =
      'A room name can have at most ${Room.maxNameLength} characters';

  void _addPeerId(ProfilesController profilesController, String peerId) {
    final String trimmed = peerId.trim();

    if (trimmed.isEmpty) {
      return;
    } else if (_peerIds.contains(trimmed)) {
      setState(() => _error = 'This peer ID is already in the room');
      return;
    } else if (trimmed == profilesController.peerId) {
      setState(() => _error = 'You are always a member of your own rooms');
      return;
    } else if (!profilesController.isValidPeerId(trimmed)) {
      setState(() => _error = 'The provided peer ID is invalid');
      return;
    } else if (_peerIds.length + 1 >= Room.maxMembers) {
      setState(() => _error = _tooManyMembers);
      return;
    }

    setState(() {
      _error = null;
      _peerIds.add(trimmed);
      _peerIdInput.clear();
    });
  }

  Future<void> _pasteRoomDetails(ProfilesController profilesController) async {
    final String? text =
        (await Clipboard.getData(Clipboard.kTextPlain))?.text?.trim();

    if (text == null || text.isEmpty) {
      setState(() => _error = 'Clipboard does not contain any text');
      return;
    }

    final parsed = parseRoomDetails(text);
    if (parsed == null) {
      setState(() => _error = 'Clipboard text is not valid room details');
      return;
    }

    // The local user is always a member, listed or not.
    final Set<String> others = parsed.peerIds.toSet()
      ..remove(profilesController.peerId);
    if (others.length + 1 > Room.maxMembers) {
      setState(() => _error = _tooManyMembers);
      return;
    }
    if (parsed.nickname.length > Room.maxNameLength) {
      setState(() => _error = _nameTooLong);
      return;
    }

    final invalid =
        others.firstWhereOrNull((p) => !profilesController.isValidPeerId(p));
    if (invalid != null) {
      setState(() => _error = 'Room details contain an invalid peer ID');
      return;
    }

    setState(() {
      _error = null;
      _nicknameInput.text = parsed.nickname;
      _peerIds
        ..clear()
        ..addAll(others);
    });
  }

  void _submit(ProfilesController profilesController) {
    final String nickname = _nicknameInput.text.trim();
    if (nickname.length > Room.maxNameLength) {
      setState(() => _error = _nameTooLong);
      return;
    }

    // the room must always contain the current profile's peer id
    final List<String> members = [..._peerIds];
    if (!members.contains(profilesController.peerId)) {
      members.add(profilesController.peerId);
    }

    if (profilesController.rooms.keys
        .contains(profilesController.hashRoomPeers(members))) {
      setState(() => _error = 'It appears this room already exists');
      return;
    }

    try {
      profilesController.addRoom(nickname, members);
      Navigator.pop(context);
    } on DartError catch (error) {
      setState(() => _error = 'Invalid peer ID: ${error.message}');
    }
  }

  @override
  Widget build(BuildContext context) {
    final profilesController = context.watch<ProfilesController>();

    final List<Contact> contacts = profilesController.contacts.values
        .where((c) =>
            !_peerIds.contains(c.peerId()) &&
            c.peerId() != profilesController.peerId)
        .toList();

    // The contact shown in the picker: the last choice while it is still
    // available, otherwise the first remaining contact.
    final String? shownPeer = contacts.any((c) => c.peerId() == selectedPeer)
        ? selectedPeer
        : contacts.firstOrNull?.peerId();

    final bool canSubmit =
        _nicknameInput.text.trim().isNotEmpty && _peerIds.isNotEmpty;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        TpTextField(
          controller: _nicknameInput,
          label: 'Room name',
          focusNode: _nicknameFocusNode,
          onChanged: (_) => setState(() {}),
        ),
        const SizedBox(height: 14),
        Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Expanded(
              child: TpTextField(
                controller: _peerIdInput,
                label: 'Peer ID',
                hint: 'string encoded peer ID',
                onChanged: (_) => setState(() => _error = null),
                onSubmitted: (value) => _addPeerId(profilesController, value),
              ),
            ),
            const SizedBox(width: 8),
            TpIconButton(
              icon: const TpIcon(TpIcons.plus, semanticLabel: 'Add peer ID'),
              tooltip: 'Add peer ID',
              onPressed: () =>
                  _addPeerId(profilesController, _peerIdInput.text),
            ),
          ],
        ),
        if (contacts.isNotEmpty) ...[
          const SizedBox(height: 14),
          Row(
            children: [
              Expanded(
                // The picker keeps its own width, sized to the longest name.
                child: Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: TpSelect<String>(
                    items: [
                      for (final Contact c in contacts)
                        TpSelectItem(value: c.peerId(), label: c.nickname()),
                    ],
                    value: shownPeer,
                    onSelected: (selected) =>
                        setState(() => selectedPeer = selected),
                    label: 'Contact',
                  ),
                ),
              ),
              const SizedBox(width: 8),
              TpIconButton(
                icon: const TpIcon(TpIcons.plus,
                    semanticLabel: 'Add contact to room'),
                tooltip: 'Add contact to room',
                onPressed: () {
                  if (shownPeer != null) {
                    _addPeerId(profilesController, shownPeer);
                  }
                },
              ),
            ],
          ),
        ],
        if (_peerIds.isNotEmpty) ...[
          const SizedBox(height: 14),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              for (final String peerId in _peerIds)
                _MemberChip(
                  label: profilesController
                          .contactWithPeerId(peerId)
                          ?.nickname() ??
                      _truncatePeerId(peerId),
                  onRemove: () => setState(() {
                    _peerIds.remove(peerId);
                    _error = null;
                  }),
                ),
            ],
          ),
        ],
        if (_error != null) _ErrorLine(_error!),
        const SizedBox(height: 18),
        // One centered line when the buttons fit; on very narrow windows
        // Create Room moves to a second line instead of being clipped.
        Wrap(
          alignment: WrapAlignment.center,
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: 12,
          runSpacing: 8,
          children: [
            TpButton(
              variant: TpButtonVariant.ghost,
              onPressed: () => _pasteRoomDetails(profilesController),
              icon: const TpIcon(TpIcons.copy, size: 18),
              label: 'Paste room details',
            ),
            TpButton(
              label: 'Create Room',
              onPressed: canSubmit ? () => _submit(profilesController) : null,
            ),
          ],
        ),
      ],
    );
  }
}

String _truncatePeerId(String peerId) {
  if (peerId.length <= 16) return peerId;
  return '${peerId.substring(0, 8)}…${peerId.substring(peerId.length - 6)}';
}

/// A removable pill showing one member of the room being created.
class _MemberChip extends StatelessWidget {
  final String label;
  final VoidCallback onRemove;

  const _MemberChip({required this.label, required this.onRemove});

  @override
  Widget build(BuildContext context) {
    return TpChip(
      padding: const EdgeInsets.only(left: 12, right: 4, top: 4, bottom: 4),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(label, style: context.tp.type.caption),
          const SizedBox(width: 4),
          SizedBox.square(
            dimension: 24,
            child: TpIconButton(
              onPressed: onRemove,
              padding: EdgeInsets.zero,
              constraints: const BoxConstraints.tightFor(width: 24, height: 24),
              icon: TpIcon(TpIcons.close,
                  size: 14, semanticLabel: 'Remove $label'),
              tooltip: 'Remove',
            ),
          ),
        ],
      ),
    );
  }
}
