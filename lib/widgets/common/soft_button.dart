import 'package:flutter/widgets.dart';
import 'package:telepathy/core/theme/tokens.dart';

/// A low-emphasis button: a quiet filled rectangle with a label.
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
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
            decoration: BoxDecoration(
              color: _hovered ? TelepathyColors.divider : TelepathyColors.panel,
              borderRadius: BorderRadius.circular(8),
            ),
            child: Text(widget.label,
                style: TelepathyText.label.copyWith(fontSize: 13)),
          ),
        ),
      ),
    );
  }
}
