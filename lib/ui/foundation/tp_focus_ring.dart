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
