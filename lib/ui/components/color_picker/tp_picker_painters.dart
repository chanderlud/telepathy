import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

void _paintThumb(Canvas canvas, Offset center, Color fill) {
  canvas.drawCircle(center, 9, Paint()..color = const Color(0x66000000));
  canvas.drawCircle(center, 8, Paint()..color = const Color(0xFFFFFFFF));
  canvas.drawCircle(center, 6, Paint()..color = fill);
}

class AreaPainter extends CustomPainter {
  AreaPainter({required this.hsv, required this.radius, required this.outline});

  final HSVColor hsv;
  final double radius;
  final Color outline;

  @override
  void paint(Canvas canvas, Size size) {
    final Rect rect = Offset.zero & size;
    final RRect rrect = RRect.fromRectAndRadius(rect, Radius.circular(radius));
    canvas.save();
    canvas.clipRRect(rrect);
    canvas.drawRect(
        rect, Paint()..color = HSVColor.fromAHSV(1, hsv.hue, 1, 1).toColor());
    canvas.drawRect(
      rect,
      Paint()
        ..shader = const LinearGradient(
          colors: <Color>[Color(0xFFFFFFFF), Color(0x00FFFFFF)],
        ).createShader(rect),
    );
    canvas.drawRect(
      rect,
      Paint()
        ..shader = const LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: <Color>[Color(0x00000000), Color(0xFF000000)],
        ).createShader(rect),
    );
    canvas.restore();
    canvas.drawRRect(
      rrect,
      Paint()
        ..style = PaintingStyle.stroke
        ..color = outline,
    );
    _paintThumb(
      canvas,
      Offset(hsv.saturation * size.width, (1 - hsv.value) * size.height),
      hsv.withAlpha(1).toColor(),
    );
  }

  @override
  bool shouldRepaint(AreaPainter old) =>
      old.hsv != hsv || old.radius != radius || old.outline != outline;
}

/// Horizontal inset that keeps strip thumbs inside the strip at 0 and 100%.
const double _stripInset = 9;

double _stripX(double fraction, double width) =>
    _stripInset + fraction * (width - 2 * _stripInset);

double stripFraction(double x, double width) =>
    ((x - _stripInset) / (width - 2 * _stripInset)).clamp(0.0, 1.0);

class HueStripPainter extends CustomPainter {
  HueStripPainter({required this.hue});

  final double hue;

  @override
  void paint(Canvas canvas, Size size) {
    final Rect rect = Offset(0, size.height / 2 - 5) & Size(size.width, 10);
    canvas.drawRRect(
      RRect.fromRectAndRadius(rect, const Radius.circular(5)),
      Paint()
        ..shader = LinearGradient(
          colors: <Color>[
            for (int h = 0; h <= 360; h += 60)
              HSVColor.fromAHSV(1, h.toDouble(), 1, 1).toColor(),
          ],
        ).createShader(rect),
    );
    _paintThumb(
      canvas,
      Offset(_stripX(hue / 360, size.width), size.height / 2),
      HSVColor.fromAHSV(1, hue, 1, 1).toColor(),
    );
  }

  @override
  bool shouldRepaint(HueStripPainter old) => old.hue != hue;
}

void _paintCheckerboard(Canvas canvas, Rect rect) {
  const double cell = 5;
  canvas.drawRect(rect, Paint()..color = const Color(0xFFBDBDBD));
  final Paint dark = Paint()..color = const Color(0xFF757575);
  for (double y = rect.top; y < rect.bottom; y += cell) {
    for (double x = rect.left; x < rect.right; x += cell) {
      final int col = ((x - rect.left) / cell).floor();
      final int row = ((y - rect.top) / cell).floor();
      if ((col + row).isOdd) {
        canvas.drawRect(
          Rect.fromLTRB(x, y, (x + cell).clamp(x, rect.right),
              (y + cell).clamp(y, rect.bottom)),
          dark,
        );
      }
    }
  }
}

class AlphaStripPainter extends CustomPainter {
  AlphaStripPainter({required this.color});

  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final Rect rect = Offset(0, size.height / 2 - 5) & Size(size.width, 10);
    final RRect rrect = RRect.fromRectAndRadius(rect, const Radius.circular(5));
    canvas.save();
    canvas.clipRRect(rrect);
    _paintCheckerboard(canvas, rect);
    canvas.drawRect(
      rect,
      Paint()
        ..shader = LinearGradient(
          colors: <Color>[color.withAlpha(0), color.withAlpha(255)],
        ).createShader(rect),
    );
    canvas.restore();
    _paintThumb(
      canvas,
      Offset(_stripX(color.a, size.width), size.height / 2),
      color,
    );
  }

  @override
  bool shouldRepaint(AlphaStripPainter old) => old.color != color;
}

class TpSwatch extends StatelessWidget {
  const TpSwatch({super.key, required this.color, required this.size});

  final Color color;
  final double size;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    return ExcludeSemantics(
      child: SizedBox.square(
        dimension: size,
        child: CustomPaint(
          painter: _SwatchPainter(
            color: color,
            radius: theme.radii.lg,
            outline: theme.colors.borderSubtle,
          ),
        ),
      ),
    );
  }
}

class _SwatchPainter extends CustomPainter {
  _SwatchPainter(
      {required this.color, required this.radius, required this.outline});

  final Color color;
  final double radius;
  final Color outline;

  @override
  void paint(Canvas canvas, Size size) {
    final Rect rect = Offset.zero & size;
    final RRect rrect = RRect.fromRectAndRadius(rect, Radius.circular(radius));
    canvas.save();
    canvas.clipRRect(rrect);
    _paintCheckerboard(canvas, rect);
    canvas.drawRect(rect, Paint()..color = color);
    canvas.restore();
    canvas.drawRRect(
      rrect,
      Paint()
        ..style = PaintingStyle.stroke
        ..color = outline,
    );
  }

  @override
  bool shouldRepaint(_SwatchPainter old) =>
      old.color != color || old.radius != radius || old.outline != outline;
}
