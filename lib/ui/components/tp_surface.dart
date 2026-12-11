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

/// A rounded card with a 1 px hairline edge.
///
/// The edge is painted over the content without taking layout space, so a
/// surface lays out exactly like an undecorated box of the same padding.
class TpSurface extends StatelessWidget {
  const TpSurface({
    super.key,
    required this.child,
    this.tone = TpSurfaceTone.panel,
    this.padding,
    this.borderRadius,
    this.color,
  });

  final Widget child;
  final TpSurfaceTone tone;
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
      child: DecoratedBox(
        position: DecorationPosition.foreground,
        decoration: BoxDecoration(
          borderRadius: radius,
          border: Border.all(color: hairline),
        ),
        child: content,
      ),
    );
  }
}
