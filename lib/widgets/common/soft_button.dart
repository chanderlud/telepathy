import 'package:flutter/widgets.dart';
import 'package:telepathy/core/theme/tokens.dart';

/// A low-emphasis button drawn like the app's pills: neutral fill and outline.
class SoftButton extends StatefulWidget {
  const SoftButton({super.key, required this.label, required this.onPressed});

  final String label;
  final VoidCallback onPressed;

  @override
  State<SoftButton> createState() => _SoftButtonState();
}

class _SoftButtonState extends State<SoftButton> {
  bool _hovered = false;

  @override
  Widget build(BuildContext context) {
    return Semantics(
      container: true,
      button: true,
      label: widget.label,
      excludeSemantics: true,
      child: MouseRegion(
        cursor: SystemMouseCursors.click,
        onEnter: (_) => setState(() => _hovered = true),
        onExit: (_) => setState(() => _hovered = false),
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: widget.onPressed,
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 120),
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 5),
            decoration: BoxDecoration(
              color:
                  _hovered ? TelepathyColors.divider : TelepathyColors.raised,
              borderRadius: BorderRadius.circular(14),
              border: Border.all(color: TelepathyColors.outline),
            ),
            child: Text(widget.label,
                style: TelepathyText.body.copyWith(fontSize: 13)),
          ),
        ),
      ),
    );
  }
}
