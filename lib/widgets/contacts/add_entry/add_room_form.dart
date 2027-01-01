import 'dart:async';

import 'package:collection/collection.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/formatting.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/models/room_details.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/contacts/add_entry/error_line.dart';

import '../peer_menu.dart';

class AddRoomForm extends StatefulWidget {
  const AddRoomForm({super.key});

  @override
  State<AddRoomForm> createState() => _AddRoomFormState();
}

class _AddRoomFormState extends State<AddRoomForm> {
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

  Future<void> _addPeerId(
      ProfilesController profilesController, String peerId) async {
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
    if (!await unblockPeers(context, <String>[trimmed],
            purpose: 'add them to this room') ||
        !mounted) {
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
    if (!mounted) return;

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
    if (!mounted ||
        !await unblockPeers(context, others,
            purpose: 'add them to this room') ||
        !mounted) {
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

    // A room can be stored under another key than its ID, which the browser once computed
    // another way.
    final String id = profilesController.hashRoomPeers(members);
    if (profilesController.rooms.values.any((room) => room.id == id)) {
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
                    unawaited(_addPeerId(profilesController, shownPeer));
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
                      truncatePeerId(peerId),
                  onRemove: () => setState(() {
                    _peerIds.remove(peerId);
                    _error = null;
                  }),
                ),
            ],
          ),
        ],
        if (_error != null) ErrorLine(_error!),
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
          Flexible(
            child: Text(
              label,
              style: context.tp.type.caption,
              overflow: TextOverflow.ellipsis,
              maxLines: 1,
            ),
          ),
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
