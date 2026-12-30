import 'dart:async';

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/widgets.dart';
import 'package:path/path.dart' as p;
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/files/saved_files.dart';
import 'package:telepathy/core/formatting.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/platform/io_shim.dart';
import 'package:telepathy/widgets/dialogs.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/chat/attachments/attachment_list.dart';
import 'package:telepathy/widgets/chat/attachments/attachment_menu.dart';
import 'package:telepathy/widgets/chat/attachments/file_row.dart';
import 'package:telepathy/widgets/contacts/peer_menu.dart';

/// The files that wait to be saved, also from calls that ended, and the saved
/// ones.
class ReceivedFilesSettings extends StatefulWidget {
  const ReceivedFilesSettings({super.key});

  @override
  State<ReceivedFilesSettings> createState() => _ReceivedFilesSettingsState();
}

class _ReceivedFilesSettingsState extends State<ReceivedFilesSettings> {
  /// Below this width, the buttons of a waiting file go under its name.
  static const double _wideRow = 480;

  late final ChatStateController _chat = context.read<ChatStateController>();

  /// Null until the folder was read.
  List<SavedFile>? _saved;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    List<SavedFile> saved = const [];
    try {
      saved = await listSavedFiles();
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

  void _showMenu(Offset position, File file) {
    unawaited(showChatAttachmentMenu(
      context,
      globalPosition: position,
      file: file,
      onDeleted: () {
        _chat.fileDeletedAt(file.path);
        unawaited(_load());
      },
    ));
  }

  Future<void> _deleteAll(List<SavedFile> files) async {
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
    for (final SavedFile saved in files) {
      try {
        await deleteSavedFile(saved.file);
        _chat.fileDeletedAt(saved.file.path);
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
    final List<ChatAttachment> waiting = chat.waitingFiles;
    final List<DownloadedFile> downloaded = chat.downloadedFiles;
    final List<SavedFile>? saved = _saved;
    final TpSpacing space = context.tp.space;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (waiting.isNotEmpty) ...[
          _buildHeader(
            context,
            'Unsaved files',
            note: 'Unsaved files are lost when you close Telepathy.',
          ),
          _buildCard(context, [
            for (final ChatAttachment file in waiting)
              _buildWaiting(context, chat, profiles, file),
          ]),
          SizedBox(height: space.xxl),
        ],
        if (kIsWeb) ...[
          _buildHeader(
            context,
            'Saved files',
            note: downloaded.isEmpty
                ? null
                : "In your browser's downloads. This list clears when you "
                    'close or reload Telepathy.',
          ),
          if (downloaded.isEmpty)
            _buildEmpty(context, 'No files saved since you opened Telepathy',
                "Files you save from a chat go to your browser's downloads.")
          else
            _buildCard(context, [
              for (final DownloadedFile file in downloaded)
                _buildDownloaded(context, profiles, file),
            ]),
        ] else if (saved != null) ...[
          _buildHeader(
            context,
            'Saved files',
            note: saved.isEmpty ? null : _summary(saved),
            action: saved.isEmpty
                ? null
                : TpButton(
                    label: 'Delete All',
                    variant: TpButtonVariant.dangerGhost,
                    onPressed: () => unawaited(_deleteAll(saved)),
                  ),
          ),
          if (saved.isEmpty)
            _buildEmpty(context, 'No saved files yet',
                'Files you save from a chat appear here.')
          else
            _buildCard(context, [
              for (final SavedFile file in saved) _buildSaved(context, file),
            ]),
        ],
        SizedBox(height: space.xxl),
      ],
    );
  }

  String _summary(List<SavedFile> files) {
    final int bytes =
        files.fold(0, (int sum, SavedFile saved) => sum + saved.size);
    final String count = files.length == 1 ? '1 file' : '${files.length} files';
    return '$count · ${formatFileSize(bytes)}';
  }

  Widget _buildHeader(BuildContext context, String title,
      {String? note, Widget? action}) {
    final TpThemeData theme = context.tp;
    return Padding(
      padding: EdgeInsets.only(bottom: theme.space.lg),
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Semantics(
                  header: true,
                  child: Text(title, style: theme.type.heading),
                ),
                if (note != null)
                  Padding(
                    padding: EdgeInsets.only(top: theme.space.xs),
                    child: Text(
                      note,
                      style: theme.type.caption
                          .copyWith(color: theme.colors.textMuted),
                    ),
                  ),
              ],
            ),
          ),
          if (action != null) action,
        ],
      ),
    );
  }

  Widget _buildCard(BuildContext context, List<Widget> rows) {
    return TpSurface(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final (int index, Widget row) in rows.indexed) ...[
            if (index > 0)
              SizedBox(
                height: 1,
                child: ColoredBox(color: context.tp.colors.borderSubtle),
              ),
            row,
          ],
        ],
      ),
    );
  }

  Widget _buildEmpty(BuildContext context, String title, String message) {
    final TpThemeData theme = context.tp;
    return TpSurface(
      padding: EdgeInsets.symmetric(
          horizontal: theme.space.gutter, vertical: theme.space.xxl * 1.5),
      child: Column(
        children: [
          TpIcon(TpIcons.file, size: 28, color: theme.colors.textHint),
          SizedBox(height: theme.space.lg),
          Text(title, textAlign: TextAlign.center, style: theme.type.strong),
          SizedBox(height: theme.space.xs),
          Text(
            message,
            textAlign: TextAlign.center,
            style: theme.type.caption.copyWith(color: theme.colors.textMuted),
          ),
        ],
      ),
    );
  }

  Widget _buildWaiting(BuildContext context, ChatStateController chat,
      ProfilesController profiles, ChatAttachment file) {
    final TpSpacing space = context.tp.space;
    final Widget actions = WaitingFileActions(
      name: file.name,
      saving: file.state == AttachmentState.saving,
      onSave: () => unawaited(_save(chat, file)),
      onDiscard: () => chat.discardFile(file),
    );
    FileRow row({Widget? trailing}) => FileRow(
          name: file.name,
          detail: _origin(profiles, file.senderId!, file.size!),
          trailing: trailing,
        );

    return Semantics(
      container: true,
      explicitChildNodes: true,
      child: Padding(
        padding: EdgeInsets.all(space.lg),
        child: LayoutBuilder(
          builder: (BuildContext context, BoxConstraints constraints) =>
              constraints.maxWidth >= _wideRow
                  ? row(trailing: actions)
                  : Column(
                      crossAxisAlignment: CrossAxisAlignment.end,
                      children: [
                        row(),
                        SizedBox(height: space.md),
                        actions,
                      ],
                    ),
        ),
      ),
    );
  }

  String _origin(ProfilesController profiles, String senderId, int size) =>
      'From ${peerLabel(profiles, senderId)} · ${formatFileSize(size)}';

  Widget _buildDownloaded(
      BuildContext context, ProfilesController profiles, DownloadedFile file) {
    final TpThemeData theme = context.tp;
    return Semantics(
      container: true,
      child: Padding(
        padding: EdgeInsets.all(theme.space.lg),
        child: FileRow(
          name: file.name,
          detail: _origin(profiles, file.senderId, file.size),
          trailing: TpIcon(TpIcons.checkCircle,
              size: 18, color: theme.colors.success, semanticLabel: 'Saved'),
        ),
      ),
    );
  }

  Widget _buildSaved(BuildContext context, SavedFile saved) {
    final TpThemeData theme = context.tp;
    return Builder(
      builder: (BuildContext rowContext) => TpPressable(
        onPressed: () =>
            _showMenu(attachmentMenuPosition(rowContext), saved.file),
        onSecondaryTapDown: (details) =>
            _showMenu(details.globalPosition, saved.file),
        child: Padding(
          padding: EdgeInsets.all(theme.space.lg),
          child: FileRow(
            name: p.basename(saved.file.path),
            detail:
                '${formatDate(saved.savedAt)} · ${formatFileSize(saved.size)}',
            trailing:
                TpIcon(TpIcons.more, size: 18, color: theme.colors.textMuted),
          ),
        ),
      ),
    );
  }
}
