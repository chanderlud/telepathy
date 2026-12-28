import 'package:flutter/widgets.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/ui/ui.dart';

class SelectedAttachments extends StatefulWidget {
  final List<DraftAttachment> attachments;
  final void Function(String name) onRemove;

  const SelectedAttachments({
    super.key,
    required this.attachments,
    required this.onRemove,
  });

  @override
  State<SelectedAttachments> createState() => _SelectedAttachmentsState();
}

class _SelectedAttachmentsState extends State<SelectedAttachments> {
  final Map<String, bool> _hovered = {};

  @override
  Widget build(BuildContext context) {
    final chips = widget.attachments.map((attachment) {
      final name = attachment.$1;

      return MouseRegion(
        onEnter: (_) => setState(() => _hovered[name] = true),
        onExit: (_) => setState(() => _hovered[name] = false),
        child: Stack(
          children: [
            Container(
              decoration: BoxDecoration(
                color: context.tp.colors.bgRaised,
                borderRadius: BorderRadius.circular(10.0),
                border: Border.all(color: context.tp.colors.borderDefault),
              ),
              margin: const EdgeInsets.only(top: 5, right: 5),
              child: Padding(
                padding:
                    const EdgeInsets.only(left: 4, right: 4, top: 2, bottom: 4),
                child: Text(name),
              ),
            ),
            // Nothing hovers on a touch screen, so the button always shows there.
            if (TpDensity.usesTouchTargets || (_hovered[name] ?? false))
              Positioned(
                right: 0,
                child: TpPressable(
                  semanticLabel: 'Remove attachment $name',
                  borderRadius: BorderRadius.circular(context.tp.radii.lg),
                  onPressed: () => widget.onRemove(name),
                  child: Container(
                    decoration: BoxDecoration(
                      color: context.tp.colors.bgRaised,
                      borderRadius: BorderRadius.circular(10.0),
                    ),
                    child: TpIcon(
                      TpIcons.trash,
                      color: context.tp.colors.danger,
                      size: 20,
                    ),
                  ),
                ),
              ),
          ],
        ),
      );
    }).toList();

    return Wrap(children: chips);
  }
}
