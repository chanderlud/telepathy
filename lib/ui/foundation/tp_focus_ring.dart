import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// Draws the keyboard focus ring around [child] when [visible].
///
/// The ring sits outside the child's bounds, so it never shifts layout.
class TpFocusRing extends StatelessWidget {
  const TpFocusRing({
    super.key,
    required this.visible,
    required this.borderRadius,
    required this.child,
  });

  final bool visible;
  final BorderRadius borderRadius;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    return CustomPaint(
      foregroundPainter: visible
          ? _FocusRingPainter(
              color: theme.colors.focusRing,
              borderRadius: borderRadius,
              width: theme.focus.width,
              gap: theme.focus.gap,
            )
          : null,
      child: child,
    );
  }
}

class _FocusRingPainter extends CustomPainter {
  _FocusRingPainter({
    required this.color,
    required this.borderRadius,
    required this.width,
    required this.gap,
  });

  final Color color;
  final BorderRadius borderRadius;
  final double width;
  final double gap;

  @override
  void paint(Canvas canvas, Size size) {
    final RRect rrect =
        borderRadius.toRRect(Offset.zero & size).inflate(gap + width / 2);
    canvas.drawRRect(
      rrect,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = width
        ..color = color,
    );
  }

  @override
  bool shouldRepaint(_FocusRingPainter oldDelegate) =>
      oldDelegate.color != color ||
      oldDelegate.borderRadius != borderRadius ||
      oldDelegate.width != width ||
      oldDelegate.gap != gap;
}

/// Tracks focus for a control that draws a [TpFocusRing].
///
/// The ring shows only while the control has focus and the keyboard is the
/// active input (the framework's traditional highlight mode), and is
/// re-evaluated when the input mode changes. The focus state is tracked here
/// rather than through [FocusableActionDetector]'s highlight callbacks,
/// which do not report focus while a mouse is connected.
mixin TpFocusHighlightMixin<T extends StatefulWidget> on State<T> {
  bool _hasFocus = false;

  /// Whether the control should draw its focus ring now.
  bool get showFocusRing =>
      _hasFocus &&
      FocusManager.instance.highlightMode == FocusHighlightMode.traditional;

  /// Records a change of the control's focus.
  void setFocusHighlighted(bool focused) {
    if (_hasFocus != focused) {
      setState(() => _hasFocus = focused);
    }
  }

  @override
  void initState() {
    super.initState();
    FocusManager.instance.addHighlightModeListener(_handleHighlightModeChange);
  }

  @override
  void dispose() {
    FocusManager.instance
        .removeHighlightModeListener(_handleHighlightModeChange);
    super.dispose();
  }

  void _handleHighlightModeChange(FocusHighlightMode mode) {
    if (_hasFocus && mounted) setState(() {});
  }
}
