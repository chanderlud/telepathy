import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/widgets.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';

/// Saves a waiting file, and says so when that fails.
Future<void> saveReceivedFile(BuildContext context, ChatStateController chat,
    ChatAttachment attachment) async {
  final bool saved = await chat.saveFile(attachment);
  if (!saved && context.mounted) {
    TpToast.show(context, 'Could not save ${attachment.name}.');
  }
}

class AttachmentList extends StatelessWidget {
  final List<ChatAttachment> attachments;

  /// Whether a contact sent the files, rather than the user.
  final bool received;
  final void Function(Offset position, ChatAttachment attachment)
      onShowAttachmentMenu;
  final void Function(Image image) onShowImagePreview;
  final void Function(ChatAttachment attachment) onSaveFile;
  final void Function(ChatAttachment attachment) onDiscardFile;

  const AttachmentList({
    super.key,
    required this.attachments,
    required this.received,
    required this.onShowAttachmentMenu,
    required this.onShowImagePreview,
    required this.onSaveFile,
    required this.onDiscardFile,
  });

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        for (final ChatAttachment attachment in attachments) ...[
          if (attachment.preview case final Image preview)
            _buildPreview(context, attachment, preview),
          if (received || attachment.preview == null)
            _buildFile(context, attachment),
        ],
      ],
    );
  }

  Widget _buildPreview(
      BuildContext context, ChatAttachment attachment, Image preview) {
    return Container(
      width: 500,
      margin: const EdgeInsets.symmetric(vertical: 5),
      child: TpPressable(
        semanticLabel: 'Preview ${attachment.name}',
        borderRadius: BorderRadius.circular(context.tp.radii.sm),
        // The image is its own affordance; a tint over it would only
        // wash out the picture.
        showStateOverlay: false,
        onPressed: () => onShowImagePreview(preview),
        onSecondaryTapDown: attachment.file == null
            ? null
            : (details) =>
                onShowAttachmentMenu(details.globalPosition, attachment),
        child: ClipRRect(
          borderRadius: BorderRadius.circular(context.tp.radii.sm),
          child: preview,
        ),
      ),
    );
  }

  Widget _buildFile(BuildContext context, ChatAttachment attachment) {
    final TpThemeData theme = context.tp;
    final bool desktop = tpIsDesktop(defaultTargetPlatform);
    // A phone cannot hand the picker's copy of a sent file to other apps.
    final bool hasMenu = attachment.file != null && (received || desktop);
    final String? detail = switch (attachment.state) {
      AttachmentState.saving => 'Saving',
      AttachmentState.deleted => 'Deleted',
      AttachmentState.refused =>
        'Not received. Save or discard waiting files, then ask for it again.',
      AttachmentState.ready ||
      AttachmentState.waiting =>
        attachment.size == null ? null : formatFileSize(attachment.size!),
    };

    final Widget label = ConstrainedBox(
      constraints: BoxConstraints(minHeight: hasMenu && !desktop ? 48 : 0),
      child: Align(
        alignment: AlignmentDirectional.centerStart,
        widthFactor: 1,
        heightFactor: 1,
        child: Wrap(
          crossAxisAlignment: WrapCrossAlignment.end,
          spacing: theme.space.sm,
          children: [
            Text('Attachment: ${attachment.name}'),
            if (detail != null)
              Text(
                detail,
                style: theme.type.micro.copyWith(color: theme.colors.textMuted),
              ),
            if (hasMenu)
              TpIcon(
                TpIcons.dropdownDown,
                size: 18,
                color: theme.colors.textMuted,
              ),
          ],
        ),
      ),
    );

    if (hasMenu) {
      // The builder's context measures this row, so the menu opens below it.
      return Builder(
        builder: (BuildContext rowContext) => TpPressable(
          borderRadius: BorderRadius.circular(theme.radii.sm),
          onPressed: () {
            final RenderBox row = rowContext.findRenderObject()! as RenderBox;
            onShowAttachmentMenu(
                row.localToGlobal(row.size.bottomLeft(Offset.zero)),
                attachment);
          },
          onSecondaryTapDown: (details) =>
              onShowAttachmentMenu(details.globalPosition, attachment),
          child: label,
        ),
      );
    }
    // Without its own node, a screen reader reads the names of all files at once.
    final Widget row = Semantics(container: true, child: label);
    if (attachment.state != AttachmentState.waiting) return row;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        row,
        Padding(
          padding: EdgeInsets.symmetric(vertical: theme.space.sm),
          child: Wrap(
            spacing: theme.space.md,
            children: [
              TpButton(
                label: 'Save',
                semanticLabel: 'Save ${attachment.name}',
                onPressed: () => onSaveFile(attachment),
              ),
              TpButton(
                label: 'Discard',
                semanticLabel: 'Discard ${attachment.name}',
                variant: TpButtonVariant.ghost,
                onPressed: () => onDiscardFile(attachment),
              ),
            ],
          ),
        ),
      ],
    );
  }
}
