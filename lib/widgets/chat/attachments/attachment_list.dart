import 'package:flutter/foundation.dart' show defaultTargetPlatform, kIsWeb;
import 'package:flutter/widgets.dart';
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/core/formatting.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/chat/attachments/attachment_menu.dart';
import 'package:telepathy/widgets/chat/attachments/file_row.dart';

/// Saves a waiting file, and says so when that fails.
Future<void> saveReceivedFile(BuildContext context, ChatStateController chat,
    ChatAttachment attachment) async {
  final bool saved = await chat.saveFile(attachment);
  if (!saved && context.mounted) {
    TpToast.show(context, 'Could not save ${attachment.name}.');
  }
}

/// The files of one message, each on a card.
class AttachmentList extends StatelessWidget {
  final List<ChatAttachment> attachments;

  /// Whether a contact sent the files, rather than the user.
  final bool received;

  /// Shown on the cards when the message has no text to show it on.
  final String? time;
  final void Function(Offset position, ChatAttachment attachment)
      onShowAttachmentMenu;
  final void Function(Image image) onShowImagePreview;
  final void Function(ChatAttachment attachment) onSaveFile;
  final void Function(ChatAttachment attachment) onDiscardFile;

  const AttachmentList({
    super.key,
    required this.attachments,
    required this.received,
    this.time,
    required this.onShowAttachmentMenu,
    required this.onShowImagePreview,
    required this.onSaveFile,
    required this.onDiscardFile,
  });

  static const double _cardWidth = 340;
  static const double _maxPreviewHeight = 260;

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment:
          received ? CrossAxisAlignment.start : CrossAxisAlignment.end,
      children: [
        for (final ChatAttachment attachment in attachments)
          Padding(
            padding: EdgeInsets.only(top: context.tp.space.xs),
            child: SizedBox(
              width: _cardWidth,
              child: _buildCard(context, attachment),
            ),
          ),
      ],
    );
  }

  Widget _buildCard(BuildContext context, ChatAttachment attachment) {
    final Image? preview = attachment.preview;
    return TpSurface(
      tone: TpSurfaceTone.raised,
      color: received ? null : context.tp.colors.accentHover,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (preview != null) _buildPreview(context, attachment, preview),
          _buildFile(context, attachment),
          // The buttons stay while the file is saved, or the keyboard focus would
          // be lost.
          if (attachment.state == AttachmentState.waiting ||
              attachment.state == AttachmentState.saving)
            Padding(
              padding: EdgeInsets.fromLTRB(context.tp.space.base, 0,
                  context.tp.space.base, context.tp.space.base),
              child: WaitingFileActions(
                name: attachment.name,
                saving: attachment.state == AttachmentState.saving,
                onSave: () => onSaveFile(attachment),
                onDiscard: () => onDiscardFile(attachment),
              ),
            ),
        ],
      ),
    );
  }

  Widget _buildPreview(
      BuildContext context, ChatAttachment attachment, Image preview) {
    final BorderRadius radius =
        BorderRadius.vertical(top: Radius.circular(context.tp.radii.lg));
    return TpPressable(
      semanticLabel: 'Preview ${attachment.name}',
      borderRadius: radius,
      // The image is its own affordance; a tint over it would only
      // wash out the picture.
      showStateOverlay: false,
      onPressed: () => onShowImagePreview(preview),
      onSecondaryTapDown: _hasMenu(attachment)
          ? (details) =>
              onShowAttachmentMenu(details.globalPosition, attachment)
          : null,
      child: ClipRRect(
        borderRadius: radius,
        child: ColoredBox(
          color: context.tp.colors.bgSunken,
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxHeight: _maxPreviewHeight),
            child: preview,
          ),
        ),
      ),
    );
  }

  /// The browser keeps the files it downloads out of reach, and a phone cannot
  /// hand the picker's copy of a sent file to other apps.
  bool _hasMenu(ChatAttachment attachment) =>
      !kIsWeb &&
      attachment.file != null &&
      (received || tpIsDesktop(defaultTargetPlatform));

  Widget _buildFile(BuildContext context, ChatAttachment attachment) {
    final TpThemeData theme = context.tp;
    final AttachmentState state = attachment.state;
    final bool refused = state == AttachmentState.refused;
    final String? status = switch (state) {
      AttachmentState.saving => 'Saving…',
      AttachmentState.discarded => 'Discarded',
      AttachmentState.deleted => 'Deleted',
      AttachmentState.ready when received => kIsWeb ? 'Downloaded' : 'Saved',
      _ => null,
    };
    final bool hasMenu = _hasMenu(attachment);

    final Widget row = Padding(
      padding: EdgeInsets.all(theme.space.base),
      child: FileRow(
        name: attachment.name,
        detail: refused
            ? 'Not received. Save or discard unsaved files, then ask the '
                'sender to try again.'
            : <String>[
                if (status != null) status,
                if (attachment.size != null) formatFileSize(attachment.size!),
                if (time != null) time!.trim(),
              ].join(' · '),
        warning: refused,
        dimmed: state == AttachmentState.discarded ||
            state == AttachmentState.deleted,
        onAccent: !received,
        trailing: hasMenu
            ? TpIcon(TpIcons.more,
                size: 18,
                color:
                    received ? theme.colors.textMuted : theme.colors.onAccent)
            : null,
      ),
    );

    // Without its own node, a screen reader reads the names of all files at once.
    if (!hasMenu) return Semantics(container: true, child: row);

    return Builder(
      builder: (BuildContext rowContext) => TpPressable(
        onPressed: () => onShowAttachmentMenu(
            attachmentMenuPosition(rowContext), attachment),
        onSecondaryTapDown: (details) =>
            onShowAttachmentMenu(details.globalPosition, attachment),
        child: row,
      ),
    );
  }
}
