import 'package:flutter/widgets.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';

/// Renders the attachments of a message.
class AttachmentList extends StatelessWidget {
  final List<ChatAttachment> attachments;
  final void Function(Offset position, File? file) onShowAttachmentMenu;
  final void Function(Image image) onShowImagePreview;

  const AttachmentList({
    super.key,
    required this.attachments,
    required this.onShowAttachmentMenu,
    required this.onShowImagePreview,
  });

  @override
  Widget build(BuildContext context) {
    final widgets = attachments.map((attachment) {
      final Image? preview = attachment.preview;
      if (preview != null) {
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
            onSecondaryTapDown: (details) =>
                onShowAttachmentMenu(details.globalPosition, attachment.file),
            child: ClipRRect(
              borderRadius: BorderRadius.circular(context.tp.radii.sm),
              child: preview,
            ),
          ),
        );
      }

      // Generic file. Its only action is the right-click menu, so it is not
      // announced as a button.
      return TpPressable(
        isButton: false,
        onSecondaryTapDown: (details) =>
            onShowAttachmentMenu(details.globalPosition, attachment.file),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.end,
          children: [
            Flexible(child: Text('Attachment: ${attachment.name}')),
            if (attachment.notSaved) ...[
              SizedBox(width: context.tp.space.sm),
              Text(
                'Not saved',
                style: context.tp.type.micro
                    .copyWith(color: context.tp.colors.textMuted),
              ),
            ],
          ],
        ),
      );
    }).toList();

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: widgets,
    );
  }
}
