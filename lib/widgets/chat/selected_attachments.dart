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
  final Map<String, bool> _focused = {};

  @override
  Widget build(BuildContext context) {
    final chips = widget.attachments.map((attachment) {
      final name = attachment.$1;
      final bool showsRemove = TpDensity.usesTouchTargets ||
          (_hovered[name] ?? false) ||
          (_focused[name] ?? false);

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
            Positioned(
              right: 0,
              child: Focus(
                canRequestFocus: false,
                skipTraversal: true,
                onFocusChange: (focused) =>
                    setState(() => _focused[name] = focused),
                // Built even while it is hidden, so that the keyboard and a
                // screen reader find it. Nothing hovers on a touch screen.
                child: Opacity(
                  opacity: showsRemove ? 1 : 0,
                  alwaysIncludeSemantics: true,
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
              ),
            ),
            if (!showsRemove)
              // A touch screen on a desktop sends no hover, so a tap shows the
              // button first. An IgnorePointer would keep a screen reader out
              // too.
              Positioned.fill(
                child: GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  excludeFromSemantics: true,
                  onTap: () => setState(() => _hovered[name] = true),
                ),
              ),
          ],
        ),
      );
    }).toList();

    return Wrap(children: chips);
  }
}
