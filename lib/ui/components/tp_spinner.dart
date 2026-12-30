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
