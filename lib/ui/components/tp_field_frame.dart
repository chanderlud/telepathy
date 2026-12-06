import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// Space kept on each side of the floating label where it cuts the outline.
const double _kNotchGap = 4;

/// The floating label is drawn at this fraction of its resting size.
const double kTpFloatingLabelScale = 0.75;

/// The filled, outlined frame shared by TpTextField and TpSelect: fill,
/// 1–2 px outline with a notch for the floating label, and the label
/// itself, which moves from [restTop] to the outline as [floatProgress]
/// goes from 0 to 1.
///
/// Fill and outline colors animate over the theme's fast duration. The
/// frame does not change the layout of [child]; the floating label paints
/// above the top edge without taking space.
class TpFieldFrame extends StatelessWidget {
  const TpFieldFrame({
    super.key,
    required this.child,
    required this.fill,
    required this.borderColor,
    required this.borderWidth,
    this.label,
    this.labelStyle,
    this.floatProgress = 0,
    this.restTop = 0,
    this.inset = 14,
    this.labelEndInset,
  });

  final Widget child;
  final Color fill;
  final Color borderColor;
  final double borderWidth;
  final String? label;

  /// Full-size label style; the floating label is this scaled to 75%.
  final TextStyle? labelStyle;

  /// 0 = resting inside the field, 1 = floating in the outline.
  final double floatProgress;

  /// Top of the resting label, relative to the frame.
  final double restTop;

  /// Horizontal start of the label (and of the text it labels).
  final double inset;

  /// Space the resting label leaves at the end of the frame (for example
  /// for a chevron). Defaults to [inset]. A label longer than the room it
  /// has is cut off with an ellipsis.
  final double? labelEndInset;

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final TextScaler textScaler = MediaQuery.textScalerOf(context);
    final Duration colorDuration = theme.motion.scaled(theme.motion.fast,
        disableAnimations:
            MediaQuery.maybeDisableAnimationsOf(context) ?? false);

    double labelWidth = 0;
    double labelHeight = 0;
    if (label != null) {
      final TextPainter painter = TextPainter(
        text: TextSpan(text: label, style: labelStyle),
        textDirection: TextDirection.ltr,
        textScaler: textScaler,
        maxLines: 1,
      )..layout();
      labelWidth = painter.width;
      labelHeight = painter.height;
      painter.dispose();
    }
    final double t = floatProgress;
    final double floatTop =
        borderWidth / 2 - labelHeight * kTpFloatingLabelScale / 2;
    final double scale = ui.lerpDouble(1, kTpFloatingLabelScale, t)!;

    return LayoutBuilder(
      builder: (BuildContext context, BoxConstraints constraints) {
        // Room for the label, as it appears on screen: up to the end inset
        // while resting, up to the far inset while floating.
        final double frameWidth = constraints.maxWidth;
        final double restRoom = frameWidth - inset - (labelEndInset ?? inset);
        final double floatRoom = frameWidth - 2 * inset;
        final double room = frameWidth.isFinite
            ? ui.lerpDouble(restRoom, floatRoom, t)!.clamp(0, double.infinity)
            : double.infinity;
        final double floatingWidth = frameWidth.isFinite
            ? (labelWidth * kTpFloatingLabelScale)
                .clamp(0, floatRoom.clamp(0, double.infinity))
            : labelWidth * kTpFloatingLabelScale;
        final double notchWidth =
            label == null ? 0 : (floatingWidth + 2 * _kNotchGap) * t;

        final Widget content = Stack(
          clipBehavior: Clip.none,
          children: <Widget>[
            child,
            if (label != null)
              PositionedDirectional(
                start: inset,
                top: ui.lerpDouble(restTop, floatTop, t),
                child: IgnorePointer(
                  child: ExcludeSemantics(
                    child: Transform.scale(
                      scale: scale,
                      alignment: AlignmentDirectional.topStart,
                      child: ConstrainedBox(
                        constraints: BoxConstraints(maxWidth: room / scale),
                        child: Text(
                          label!,
                          style: labelStyle,
                          maxLines: 1,
                          softWrap: false,
                          overflow: TextOverflow.ellipsis,
                          textScaler: textScaler,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
          ],
        );

        return TweenAnimationBuilder<Color?>(
          tween: ColorTween(end: borderColor),
          duration: colorDuration,
          builder: (BuildContext context, Color? border, Widget? child) {
            return TweenAnimationBuilder<Color?>(
              tween: ColorTween(end: fill),
              duration: colorDuration,
              builder: (BuildContext context, Color? fillColor, Widget? child) {
                return CustomPaint(
                  painter: _OutlinePainter(
                    fill: fillColor ?? fill,
                    borderColor: border ?? borderColor,
                    borderWidth: borderWidth,
                    radius: theme.radii.lg,
                    notchStart: inset - _kNotchGap,
                    notchWidth: notchWidth,
                  ),
                  child: child,
                );
              },
              child: child,
            );
          },
          child: content,
        );
      },
    );
  }
}

/// Paints the field fill and its outline, leaving a gap in the top edge for
/// the floating label.
class _OutlinePainter extends CustomPainter {
  _OutlinePainter({
    required this.fill,
    required this.borderColor,
    required this.borderWidth,
    required this.radius,
    required this.notchStart,
    required this.notchWidth,
  });

  final Color fill;
  final Color borderColor;
  final double borderWidth;
  final double radius;
  final double notchStart;
  final double notchWidth;

  @override
  void paint(Canvas canvas, Size size) {
    final RRect outer =
        RRect.fromRectAndRadius(Offset.zero & size, Radius.circular(radius));
    canvas.drawRRect(outer, Paint()..color = fill);

    // Stroke along the centre of the border so it stays inside the box.
    final RRect line = outer.deflate(borderWidth / 2);
    final Paint stroke = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = borderWidth
      ..color = borderColor;
    if (notchWidth <= 0) {
      canvas.drawRRect(line, stroke);
      return;
    }
    final double r = line.tlRadiusX;
    final double gapStart = notchStart.clamp(line.left + r, line.right - r);
    final double gapEnd =
        (notchStart + notchWidth).clamp(gapStart, line.right - r);
    final Radius corner = Radius.circular(r);
    final Path path = Path()
      ..moveTo(gapStart, line.top)
      ..lineTo(line.left + r, line.top)
      ..arcToPoint(Offset(line.left, line.top + r),
          radius: corner, clockwise: false)
      ..lineTo(line.left, line.bottom - r)
      ..arcToPoint(Offset(line.left + r, line.bottom),
          radius: corner, clockwise: false)
      ..lineTo(line.right - r, line.bottom)
      ..arcToPoint(Offset(line.right, line.bottom - r),
          radius: corner, clockwise: false)
      ..lineTo(line.right, line.top + r)
      ..arcToPoint(Offset(line.right - r, line.top),
          radius: corner, clockwise: false)
      ..lineTo(gapEnd, line.top);
    canvas.drawPath(path, stroke);
  }

  @override
  bool shouldRepaint(_OutlinePainter oldDelegate) =>
      oldDelegate.fill != fill ||
      oldDelegate.borderColor != borderColor ||
      oldDelegate.borderWidth != borderWidth ||
      oldDelegate.radius != radius ||
      oldDelegate.notchStart != notchStart ||
      oldDelegate.notchWidth != notchWidth;
}
