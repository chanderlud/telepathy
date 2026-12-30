import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/contacts/add_entry/error_line.dart';
import 'package:telepathy/widgets/dialogs.dart';

import '../peer_menu.dart';

class AddContactForm extends StatefulWidget {
  const AddContactForm({super.key});

  @override
  State<AddContactForm> createState() => _AddContactFormState();
}

class _AddContactFormState extends State<AddContactForm> {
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
    if (!mounted || text == null || text.trim().isEmpty) return;
    _peerIdInput.text = text.trim();
    setState(() => _error = null);
  }

  Future<void> _submit(
      ProfilesController profilesController, Telepathy telepathy) async {
    final String nickname = _nicknameInput.text.trim();
    final String peerId = _peerIdInput.text.trim();

    if (profilesController.contacts.values.any((c) => c.peerId() == peerId)) {
      setState(() => _error = 'A contact for this peer ID already exists');
      return;
    } else if (profilesController.peerId == peerId) {
      setState(() => _error = 'You cannot add yourself as a contact');
      return;
    }
    if (!await unblockPeers(context, <String>[peerId],
            purpose: 'add them as a contact') ||
        !mounted) {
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
            if (canSubmit) unawaited(_submit(profilesController, telepathy));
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
                  if (canSubmit) {
                    unawaited(_submit(profilesController, telepathy));
                  }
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
        if (_error != null) ErrorLine(_error!),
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
