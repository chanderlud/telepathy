import 'dart:math';

import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';

class GradientMiniLineChart extends StatelessWidget {
  final List<int> values;
  final int version;
  final int maxValue;
  final double strokeWidth;

  const GradientMiniLineChart({
    super.key,
    required this.values,
    required this.version,
    required this.maxValue,
    this.strokeWidth = 2,
  });

  @override
  Widget build(BuildContext context) {
    return SizedBox(
      width: 250,
      height: 50,
      child: CustomPaint(
        painter: _GradientMiniLineChartPainter(
          values: values,
          version: version,
          maxValue: maxValue,
          strokeWidth: strokeWidth,
          colors: context.tp.colors,
        ),
      ),
    );
  }
}

class _GradientMiniLineChartPainter extends CustomPainter {
  final List<int> values;
  final int version;
  final int maxValue;
  final double strokeWidth;
  final TpColors colors;

  /// The meter colors are theme constants, so the shader cache only needs
  /// to track the size.
  LinearGradient get _gradient => LinearGradient(
        begin: Alignment.bottomCenter,
        end: Alignment.topCenter,
        colors: [
          colors.meterLow,
          colors.meterMid,
          colors.meterHigh,
        ],
        stops: const [0.0, 0.5, 1.0],
      );

  static Size _cachedSize = Size.zero;
  static Shader? _cachedShader;

  _GradientMiniLineChartPainter({
    required this.values,
    required this.version,
    required this.maxValue,
    required this.strokeWidth,
    required this.colors,
  });

  @override
  void paint(Canvas canvas, Size size) {
    if (values.isEmpty) return;

    double maximum = max(maxValue.toDouble(), 1);
    final clamped = values
        .map((v) => (1 - (v.toDouble() / maximum)) * size.height)
        .map((v) => v.clamp(1, size.height).toDouble())
        .toList();

    final count = clamped.length;

    // Build the full path once
    final path = Path();
    final dx = size.width / (count - 1);

    path.moveTo(0, clamped[0]);
    for (int i = 1; i < count; i++) {
      final x = dx * i;
      path.lineTo(x, clamped[i]);
    }

    final bounds = Offset.zero & size;

    // 1) Draw the line in a solid color into a layer
    canvas.saveLayer(bounds, Paint());

    final linePaint = Paint()
      // Only the alpha matters: the gradient below is masked onto the line.
      ..color = colors.textPrimary
      ..style = PaintingStyle.stroke
      ..strokeWidth = strokeWidth
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round
      ..isAntiAlias = true;

    canvas.drawPath(path, linePaint);

    // 2) Draw vertical gradient, masked to the line with srcIn
    if (_cachedShader == null || _cachedSize != size) {
      _cachedSize = size;
      _cachedShader = _gradient.createShader(bounds);
    }

    final gradientPaint = Paint()
      ..shader = _cachedShader
      ..blendMode = BlendMode.srcIn;

    canvas.drawRect(bounds, gradientPaint);

    canvas.restore();
  }

  @override
  bool shouldRepaint(covariant _GradientMiniLineChartPainter oldDelegate) {
    return oldDelegate.version != version ||
        oldDelegate.strokeWidth != strokeWidth;
  }
}
