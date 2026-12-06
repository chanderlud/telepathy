import 'dart:typed_data';
import 'package:flutter/widgets.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/ui/ui.dart';

/// Renders attachments for a [ChatMessage].
class AttachmentList extends StatelessWidget {
  final List<(String, Uint8List)> attachments;
  final Map<String, (File?, Image?)> files;
  final void Function(Offset position, File? file) onShowAttachmentMenu;
  final void Function(Image image) onShowImagePreview;

  const AttachmentList({
    super.key,
    required this.attachments,
    required this.files,
    required this.onShowAttachmentMenu,
    required this.onShowImagePreview,
  });

  @override
  Widget build(BuildContext context) {
    final widgets = attachments.map((attachment) {
      final file = files[attachment.$1];

      if (file == null) {
        DebugConsole.debug('Attachment file is null');
        return Text('Attachment: ${attachment.$1}');
      }

      // Image preview.
      if (file.$2 != null) {
        return Container(
          width: 500,
          margin: const EdgeInsets.symmetric(vertical: 5),
          child: TpPressable(
            semanticLabel: 'Preview ${attachment.$1}',
            borderRadius: BorderRadius.circular(context.tp.radii.sm),
            // The image is its own affordance; a tint over it would only
            // wash out the picture.
            showStateOverlay: false,
            onPressed: () => onShowImagePreview(file.$2!),
            onSecondaryTapDown: (details) =>
                onShowAttachmentMenu(details.globalPosition, file.$1),
            child: ClipRRect(
              borderRadius: BorderRadius.circular(context.tp.radii.sm),
              child: file.$2!,
            ),
          ),
        );
      }

      // Generic file. Its only action is the right-click menu, so it is not
      // announced as a button.
      return TpPressable(
        isButton: false,
        onSecondaryTapDown: (details) =>
            onShowAttachmentMenu(details.globalPosition, file.$1),
        child: Text('Attachment: ${attachment.$1}'),
      );
    }).toList();

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: widgets,
    );
  }
}
