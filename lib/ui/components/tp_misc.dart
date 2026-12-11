import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// An indeterminate progress spinner: a rotating accent arc in a 36 px box.
class TpSpinner extends StatefulWidget {
  const TpSpinner({
    super.key,
    this.size = 36,
    this.strokeWidth = 4,
    this.semanticLabel,
  });

  final double size;
  final double strokeWidth;
  final String? semanticLabel;

  @override
  State<TpSpinner> createState() => _TpSpinnerState();
}

class _TpSpinnerState extends State<TpSpinner>
    with SingleTickerProviderStateMixin {
  late final AnimationController _controller = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 1100),
  )..repeat();

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    return Semantics(
      container: widget.semanticLabel != null,
      label: widget.semanticLabel,
      liveRegion: widget.semanticLabel != null,
      child: SizedBox.square(
        dimension: widget.size,
        child: AnimatedBuilder(
          animation: _controller,
          builder: (BuildContext context, Widget? _) => CustomPaint(
            painter: _ArcPainter(
              t: _controller.value,
              color: theme.colors.accent,
              track: theme.colors.bgRaised,
              strokeWidth: widget.strokeWidth,
            ),
          ),
        ),
      ),
    );
  }
}

class _ArcPainter extends CustomPainter {
  _ArcPainter({
    required this.t,
    required this.color,
    required this.track,
    required this.strokeWidth,
  });

  final double t;
  final Color color;
  final Color track;
  final double strokeWidth;

  @override
  void paint(Canvas canvas, Size size) {
    final Rect rect = (Offset.zero & size).deflate(strokeWidth / 2);
    final Paint paint = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = strokeWidth
      ..strokeCap = StrokeCap.round;
    canvas.drawArc(rect, 0, math.pi * 2, false, paint..color = track);
    final double start = t * math.pi * 2 - math.pi / 2;
    canvas.drawArc(rect, start, math.pi * 0.6, false, paint..color = color);
  }

  @override
  bool shouldRepaint(_ArcPainter old) =>
      old.t != t || old.color != color || old.track != track;
}

/// A circular avatar of [radius] holding a centered [child]. The fill
/// defaults to the accent color.
class TpAvatar extends StatelessWidget {
  const TpAvatar({
    super.key,
    required this.radius,
    required this.child,
    this.backgroundColor,
  });

  final double radius;
  final Widget child;
  final Color? backgroundColor;

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    // Accent avatars get the lit-from-above gradient of primary buttons;
    // a custom color stays flat so it matches what the caller chose.
    final Gradient? gradient = backgroundColor == null
        ? LinearGradient(
            begin: Alignment.topCenter,
            end: Alignment.bottomCenter,
            colors: <Color>[theme.colors.accentLight, theme.colors.accentHover],
          )
        : null;
    return Container(
      width: radius * 2,
      height: radius * 2,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: backgroundColor,
        gradient: gradient,
        shape: BoxShape.circle,
        border: Border.all(color: theme.colors.borderHover),
      ),
      child: child,
    );
  }
}

/// A 1 px horizontal rule centered in a [height] tall box.
class TpDivider extends StatelessWidget {
  const TpDivider({
    super.key,
    this.height = 16,
    this.indent = 0,
    this.endIndent = 0,
    this.color,
  });

  final double height;
  final double indent;
  final double endIndent;
  final Color? color;

  @override
  Widget build(BuildContext context) {
    return SizedBox(
      height: height,
      child: Center(
        child: Container(
          height: 1,
          margin: EdgeInsetsDirectional.only(start: indent, end: endIndent),
          color: color ?? context.tp.colors.borderSubtle,
        ),
      ),
    );
  }
}

/// A rounded label surface for member names and similar tags.
class TpChip extends StatelessWidget {
  const TpChip({
    super.key,
    required this.child,
    this.padding = const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
    this.outlined = false,
  });

  final Widget child;
  final EdgeInsetsGeometry padding;

  /// Adds a subtle outline, for chips placed on surfaces of the same color.
  final bool outlined;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    return Container(
      padding: padding,
      decoration: BoxDecoration(
        color: theme.colors.bgRaised,
        borderRadius: BorderRadius.circular(theme.radii.chip),
        border: Border.all(
          color:
              outlined ? theme.colors.borderHover : theme.colors.borderSubtle,
        ),
      ),
      child: child,
    );
  }
}
