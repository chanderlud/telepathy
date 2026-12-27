import 'dart:async';

import 'package:collection/collection.dart';
import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/widgets.dart';
import 'package:path/path.dart' as p;
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/chat/attachment_list.dart';
import 'package:telepathy/widgets/chat/attachment_menu.dart';

/// The files that wait to be saved, also from calls that ended, and the saved
/// ones.
class ReceivedFilesSettings extends StatefulWidget {
  const ReceivedFilesSettings({super.key});

  @override
  State<ReceivedFilesSettings> createState() => _ReceivedFilesSettingsState();
}

class _ReceivedFilesSettingsState extends State<ReceivedFilesSettings> {
  /// Null until the folder was read.
  List<ChatAttachment>? _saved;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    List<ChatAttachment> saved = const [];
    try {
      saved = [
        for (final (:File file, :int size) in await listSavedFiles())
          ChatAttachment(p.basename(file.path), file: file, size: size),
      ];
    } catch (error) {
      DebugConsole.warn('Failed to list received files: $error');
      if (mounted) TpToast.show(context, 'Could not read your saved files.');
    }
    if (mounted) setState(() => _saved = saved);
  }

  Future<void> _save(ChatStateController chat, ChatAttachment file) async {
    await saveReceivedFile(context, chat, file);
    await _load();
  }

  void _showMenu(Offset position, ChatAttachment attachment) {
    unawaited(showChatAttachmentMenu(
      context,
      globalPosition: position,
      file: attachment.file!,
      onDeleted: () => unawaited(_load()),
    ));
  }

  Future<void> _deleteAll(List<ChatAttachment> files) async {
    final bool delete = await confirm(
      context,
      title: 'Delete all saved files?',
      message: files.length == 1
          ? '1 file will be deleted from this device.'
          : '${files.length} files will be deleted from this device.',
      action: 'Delete All',
      variant: TpButtonVariant.danger,
    );
    if (!delete) return;

    bool failed = false;
    for (final ChatAttachment attachment in files) {
      try {
        await deleteSavedFile(attachment.file!);
      } catch (_) {
        failed = true;
      }
    }
    if (failed && mounted) {
      TpToast.show(context, 'Some files could not be deleted.');
    }
    await _load();
  }

  @override
  Widget build(BuildContext context) {
    final ChatStateController chat = context.watch<ChatStateController>();
    final ProfilesController profiles = context.watch<ProfilesController>();
    final Map<String, List<ChatAttachment>> waiting = chat.waitingFiles
        .groupListsBy((ChatAttachment attachment) => attachment.senderId!);
    final List<ChatAttachment>? saved = _saved;
    final TpThemeData theme = context.tp;
    final TextStyle note =
        theme.type.base.copyWith(color: theme.colors.textMuted);

    AttachmentList list(List<ChatAttachment> files) => AttachmentList(
          attachments: files,
          received: true,
          onShowAttachmentMenu: _showMenu,
          onShowImagePreview: (_) {},
          onSaveFile: (ChatAttachment file) => unawaited(_save(chat, file)),
          onDiscardFile: chat.discardFile,
        );

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (waiting.isNotEmpty) ...[
          _heading(theme, 'Waiting for you'),
          Text('Save these before you close Telepathy, or they are lost.',
              style: note),
          for (final MapEntry(key: peerId, value: files)
              in waiting.entries) ...[
            SizedBox(height: theme.space.lg),
            Text(
              'From ${profiles.contactWithPeerId(peerId)?.nickname() ?? 'a deleted contact'}',
              style: theme.type.label,
            ),
            list(files),
          ],
          SizedBox(height: theme.space.xxl),
        ],
        _heading(theme, 'Saved'),
        if (kIsWeb)
          Text("Files you save go to your browser's Downloads folder.",
              style: note)
        else if (saved != null && saved.isEmpty)
          Text('Files you save during a call appear here.', style: note)
        else if (saved != null) ...[
          list(saved),
          SizedBox(height: theme.space.lg),
          TpButton(
            label: 'Delete All',
            variant: TpButtonVariant.danger,
            onPressed: () => unawaited(_deleteAll(saved)),
          ),
        ],
        SizedBox(height: theme.space.xxl),
      ],
    );
  }

  Widget _heading(TpThemeData theme, String text) => Padding(
        padding: EdgeInsets.only(bottom: theme.space.sm),
        child: Semantics(
          header: true,
          child: Text(text, style: theme.type.heading),
        ),
      );
}
