import 'package:flutter/widgets.dart';
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/core/files/saved_files.dart';
import 'package:telepathy/core/formatting.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/chat/attachments/file_row.dart';

/// The files waiting in the composer.
class SelectedAttachments extends StatelessWidget {
  final List<DraftAttachment> attachments;
  final void Function(String name) onRemove;

  const SelectedAttachments({
    super.key,
    required this.attachments,
    required this.onRemove,
  });

  @override
  Widget build(BuildContext context) {
    if (attachments.isEmpty) return const SizedBox.shrink();
    final TpSpacing space = context.tp.space;
    final List<Widget> chips = [
      for (final DraftAttachment attachment in attachments)
        _buildChip(context, attachment),
    ];

    // A finger scrolls sideways easily, and a mouse does not.
    if (TpDensity.usesTouchTargets) {
      return LayoutBuilder(
        builder: (BuildContext context, BoxConstraints constraints) =>
            SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          // Starts at the file attached last.
          reverse: true,
          padding: EdgeInsets.only(top: space.md),
          child: Row(
            spacing: space.md,
            children: [
              for (final Widget chip in chips)
                ConstrainedBox(
                  constraints: BoxConstraints(maxWidth: constraints.maxWidth),
                  child: chip,
                ),
            ],
          ),
        ),
      );
    }

    return ConstrainedBox(
      // Three rows.
      constraints: const BoxConstraints(maxHeight: 120),
      child: SingleChildScrollView(
        padding: EdgeInsets.only(top: space.md),
        child: Wrap(
          spacing: space.md,
          runSpacing: space.md,
          children: chips,
        ),
      ),
    );
  }

  Widget _buildChip(BuildContext context, DraftAttachment attachment) {
    final TpThemeData theme = context.tp;
    final (String name, bytes, file: _) = attachment;
    // The name needs the room more when the text is large.
    final bool showSize = MediaQuery.textScalerOf(context).scale(1) < 1.5;

    return TpSurface(
      tone: TpSurfaceTone.raised,
      padding: EdgeInsets.only(left: theme.space.base),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          TpIcon(
            isImageName(name) ? TpIcons.image : TpIcons.file,
            size: 16,
            color: theme.colors.accentText,
          ),
          SizedBox(width: theme.space.md),
          Flexible(
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 180),
              child: FileName(name, style: theme.type.caption, oneLine: true),
            ),
          ),
          if (showSize) ...[
            SizedBox(width: theme.space.md),
            Text(
              formatFileSize(bytes.length),
              style: theme.type.small.copyWith(color: theme.colors.textMuted),
            ),
          ],
          TpIconButton(
            semanticLabel: 'Remove attachment $name',
            density: TpDensity.platformDefault,
            onPressed: () => onRemove(name),
            icon: TpIcon(
              TpIcons.close,
              size: 14,
              color: theme.colors.textMuted,
            ),
          ),
        ],
      ),
    );
  }
}
