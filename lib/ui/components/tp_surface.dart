import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// How far a [TpSurface] sits from the window background.
enum TpSurfaceTone {
  /// Recessed wells inside a panel, such as the contacts list.
  sunken,

  /// Top-level cards on the window background.
  panel,

  /// Cards and rows that sit on a panel or well.
  raised,
}

/// A rounded card with a hairline edge.
///
/// With [accentEdge] the edge brightens to the accent color at the top-left
/// corner and fades into the hairline along the top and left sides. This is
/// Telepathy's signature: top-level panels and dialogs carry it, so the
/// user's accent color frames the window without filling it.
class TpSurface extends StatelessWidget {
  const TpSurface({
    super.key,
    required this.child,
    this.tone = TpSurfaceTone.panel,
    this.accentEdge = false,
    this.padding,
    this.borderRadius,
    this.color,
  });

  final Widget child;
  final TpSurfaceTone tone;
  final bool accentEdge;
  final EdgeInsetsGeometry? padding;

  /// Defaults to the theme's large radius on every corner.
  final BorderRadius? borderRadius;

  /// Overrides the tone's fill.
  final Color? color;

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final BorderRadius radius =
        borderRadius ?? BorderRadius.circular(theme.radii.lg);
    final Color fill = color ??
        switch (tone) {
          TpSurfaceTone.sunken => theme.colors.bgSunken,
          TpSurfaceTone.panel => theme.colors.bgPanel,
          TpSurfaceTone.raised => theme.colors.bgRaised,
        };
    final Color hairline = tone == TpSurfaceTone.raised
        ? theme.colors.borderDefault
        : theme.colors.borderSubtle;

    Widget content = child;
    if (padding != null) content = Padding(padding: padding!, child: content);
    return DecoratedBox(
      decoration: BoxDecoration(color: fill, borderRadius: radius),
      child: CustomPaint(
        foregroundPainter: TpEdgePainter(
          borderRadius: radius,
          hairline: hairline,
          edge: accentEdge ? theme.colors.accentEdge : null,
        ),
        child: content,
      ),
    );
  }
}

/// Paints a 1 px rounded edge inside its box. When [edge] is set, the
/// stroke glows with [edge] at the top-left corner and fades into
/// [hairline] over a fixed distance, so wide and narrow boxes show the
/// same corner.
class TpEdgePainter extends CustomPainter {
  const TpEdgePainter({
    required this.borderRadius,
    required this.hairline,
    this.edge,
    this.width = 1,
  });

  final BorderRadius borderRadius;
  final Color hairline;
  final Color? edge;
  final double width;

  /// Distance from the corner at which the glow has faded into the hairline.
  static const double glowReach = 360;

  @override
  void paint(Canvas canvas, Size size) {
    final RRect line =
        borderRadius.toRRect(Offset.zero & size).deflate(width / 2);
    final Paint stroke = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = width
      ..color = hairline;
    final Color? glow = edge;
    if (glow != null) {
      // The paint's alpha scales a shader's output, so the gradient needs an
      // opaque paint color to show its own colors.
      stroke
        ..color = const Color(0xFFFFFFFF)
        ..shader = RadialGradient(
          colors: <Color>[glow, Color.lerp(glow, hairline, 0.55)!, hairline],
          stops: const <double>[0, 0.45, 1],
        ).createShader(Rect.fromCircle(center: Offset.zero, radius: glowReach));
    }
    canvas.drawRRect(line, stroke);
  }

  @override
  bool shouldRepaint(TpEdgePainter oldDelegate) =>
      oldDelegate.borderRadius != borderRadius ||
      oldDelegate.hairline != hairline ||
      oldDelegate.edge != edge ||
      oldDelegate.width != width;
}

/// The window background: the app color with a faint accent glow from the
/// top-left corner, echoing the panels' accent edge.
class TpBackdrop extends StatelessWidget {
  const TpBackdrop({super.key, required this.child});

  final Widget child;

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final Color accent = theme.colors.accent;
    return ColoredBox(
      color: theme.colors.bgApp,
      child: DecoratedBox(
        decoration: BoxDecoration(
          gradient: RadialGradient(
            center: Alignment.topLeft,
            radius: 1.5,
            colors: <Color>[
              accent.withValues(alpha: 0.12),
              accent.withValues(alpha: 0.035),
              accent.withValues(alpha: 0),
            ],
            stops: const <double>[0, 0.45, 1],
          ),
        ),
        child: child,
      ),
    );
  }
}
