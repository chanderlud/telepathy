import 'package:flutter/widgets.dart';
import 'package:telepathy/widgets/chat/attachments/attachment_list.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';

class MessageItem extends StatelessWidget {
  final ChatEntry entry;
  final bool isSender;
  final void Function(Offset position, ChatAttachment attachment)
      onShowAttachmentMenu;
  final void Function(Image image) onShowImagePreview;
  final void Function(ChatAttachment attachment) onSaveFile;
  final void Function(ChatAttachment attachment) onDiscardFile;

  const MessageItem({
    super.key,
    required this.entry,
    required this.isSender,
    required this.onShowAttachmentMenu,
    required this.onShowImagePreview,
    required this.onSaveFile,
    required this.onDiscardFile,
  });

  @override
  Widget build(BuildContext context) {
    // Wide enough for comfortable reading on a large window.
    const double maxBubbleWidth = 560;
    // Keeps the two sides apart where a message would fill the width.
    final double gutter = context.tp.space.gutter * 2;
    final children = <Widget>[
      if (entry.text.isNotEmpty)
        Container(
          constraints: const BoxConstraints(maxWidth: maxBubbleWidth),
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 7),
          decoration: BoxDecoration(
            color: isSender
                ? context.tp.colors.accentHover
                : context.tp.colors.bgRaised,
            border: Border.all(
              color: isSender
                  ? context.tp.colors.transparent
                  : context.tp.colors.borderDefault,
            ),
            borderRadius: BorderRadius.only(
              topLeft: const Radius.circular(10.0),
              topRight: const Radius.circular(10.0),
              bottomLeft: Radius.circular(isSender ? 10.0 : 0),
              bottomRight: Radius.circular(isSender ? 0 : 10.0),
            ),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.end,
            children: [
              // Flexible lets long messages wrap inside the bubble instead
              // of overflowing the row.
              Flexible(
                child: TpSelectableText(
                  entry.text,
                  // The accent selection would vanish on the accent-filled
                  // sent bubble, so sent text selects in translucent white.
                  selectionColor: isSender
                      ? context.tp.colors.selectionOnAccent
                      : context.tp.colors.selection,
                ),
              ),
              const SizedBox(width: 5),
              Text(
                entry.time,
                style: context.tp.type.micro
                    .copyWith(color: context.tp.colors.textMuted),
              ),
            ],
          ),
        ),
      if (entry.attachments.isNotEmpty)
        AttachmentList(
          attachments: entry.attachments,
          received: !isSender,
          time: entry.text.isEmpty ? entry.time : null,
          onShowAttachmentMenu: onShowAttachmentMenu,
          onShowImagePreview: onShowImagePreview,
          onSaveFile: onSaveFile,
          onDiscardFile: onDiscardFile,
        ),
    ];

    return Padding(
      padding: EdgeInsets.only(
        left: isSender ? gutter : 0,
        right: isSender ? 0 : gutter,
        bottom: context.tp.space.lg,
      ),
      child: Align(
        alignment: isSender ? Alignment.centerRight : Alignment.centerLeft,
        child: Column(
          crossAxisAlignment:
              isSender ? CrossAxisAlignment.end : CrossAxisAlignment.start,
          children: children,
        ),
      ),
    );
  }
}
