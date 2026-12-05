import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/interface_controller.dart';
import 'package:telepathy/core/theme/tokens.dart';

/// A selectable card in a single-choice group: a radio dot, a title, and a description.
class OptionCard extends StatefulWidget {
  const OptionCard({
    super.key,
    required this.title,
    required this.description,
    required this.selected,
    required this.onSelected,
    this.note,
    this.enabled = true,
  });

  final String title;

  /// Muted text after the title, such as "(recommended)".
  final String? note;
  final String description;
  final bool selected;
  final bool enabled;
  final VoidCallback onSelected;

  @override
  State<OptionCard> createState() => _OptionCardState();
}

class _OptionCardState extends State<OptionCard> {
  bool _hovered = false;

  @override
  Widget build(BuildContext context) {
    final Color accent = _accentColor(context);
    final Color border = widget.selected
        ? accent
        : (_hovered && widget.enabled
            ? TelepathyColors.divider
            : const Color(0x00000000));

    final Widget card = AnimatedContainer(
      duration: const Duration(milliseconds: 120),
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
      decoration: BoxDecoration(
        color: TelepathyColors.panel,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: border, width: 2),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: _RadioDot(selected: widget.selected, color: accent),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text.rich(TextSpan(children: [
                  TextSpan(text: widget.title, style: TelepathyText.label),
                  if (widget.note != null)
                    TextSpan(
                        text: '  ${widget.note}', style: TelepathyText.caption),
                ])),
                const SizedBox(height: 2),
                Text(widget.description, style: TelepathyText.caption),
              ],
            ),
          ),
        ],
      ),
    );

    return Semantics(
      inMutuallyExclusiveGroup: true,
      checked: widget.selected,
      enabled: widget.enabled,
      label: widget.title,
      child: Opacity(
        opacity: widget.enabled ? 1 : 0.5,
        child: MouseRegion(
          cursor: widget.enabled
              ? SystemMouseCursors.click
              : SystemMouseCursors.forbidden,
          onEnter: (_) => setState(() => _hovered = true),
          onExit: (_) => setState(() => _hovered = false),
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap:
                widget.enabled && !widget.selected ? widget.onSelected : null,
            child: card,
          ),
        ),
      ),
    );
  }

  /// The user's configured accent color.
  Color _accentColor(BuildContext context) =>
      Color(context.select<InterfaceController, int>((c) => c.primaryColor));
}

class _RadioDot extends StatelessWidget {
  const _RadioDot({required this.selected, required this.color});

  final bool selected;
  final Color color;

  @override
  Widget build(BuildContext context) {
    return Container(
      width: 16,
      height: 16,
      decoration: BoxDecoration(
        shape: BoxShape.circle,
        border: Border.all(
            color: selected ? color : TelepathyColors.muted, width: 2),
      ),
      alignment: Alignment.center,
      child: selected
          ? Container(
              width: 8,
              height: 8,
              decoration: BoxDecoration(shape: BoxShape.circle, color: color),
            )
          : null,
    );
  }
}
