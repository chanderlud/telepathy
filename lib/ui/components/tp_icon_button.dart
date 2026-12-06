import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/tp_tooltip.dart';
import 'package:telepathy/ui/foundation/tp_density.dart';
import 'package:telepathy/ui/foundation/tp_pressable.dart';
import 'package:telepathy/ui/foundation/tp_state_overlay.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// A square button around an icon, with a rounded hover tint.
///
/// Sizing matches the icon buttons the app used before: [padding] around
/// the icon, at least 40 x 40 (or [constraints]), adjusted by [density],
/// and padded to a 48 px layout box on touch platforms unless
/// [shrinkWrap] is set.
class TpIconButton extends StatelessWidget {
  const TpIconButton({
    super.key,
    required this.icon,
    required this.onPressed,
    this.tooltip,
    this.semanticLabel,
    this.padding = const EdgeInsets.all(8),
    this.constraints,
    this.density = TpDensity.standard,
    this.shrinkWrap = false,
    this.focusNode,
    this.autofocus = false,
  });

  /// Usually a TpIcon. Its own semantic label, if any, names the button
  /// when [semanticLabel] and [tooltip] are null.
  final Widget icon;

  /// Null disables the button.
  final VoidCallback? onPressed;

  /// Shown on hover and keyboard focus, and used as the accessible name.
  final String? tooltip;

  /// Accessible name when there is no tooltip.
  final String? semanticLabel;
  final EdgeInsets padding;

  /// Size bounds before the density adjustment. Defaults to a 40 x 40
  /// minimum.
  final BoxConstraints? constraints;
  final TpDensity density;

  /// Skips the 48 px touch-platform layout padding.
  final bool shrinkWrap;
  final FocusNode? focusNode;
  final bool autofocus;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final double adjust = density.adjustment;
    final EdgeInsets effectivePadding = EdgeInsets.fromLTRB(
      padding.left + math.max(0, adjust),
      math.max(0, padding.top + adjust),
      padding.right + math.max(0, adjust),
      math.max(0, padding.bottom + adjust),
    );
    final BoxConstraints base =
        constraints ?? const BoxConstraints(minWidth: 40, minHeight: 40);
    final double minWidth = math.max(0, base.minWidth + adjust);
    final double minHeight = math.max(0, base.minHeight + adjust);
    final BoxConstraints effective = BoxConstraints(
      minWidth: minWidth,
      maxWidth: math.max(minWidth, base.maxWidth),
      minHeight: minHeight,
      maxHeight: math.max(minHeight, base.maxHeight),
    );
    final BorderRadius radius = BorderRadius.circular(theme.radii.md);
    final bool enabled = onPressed != null;

    Widget button = TpPressable.builder(
      onPressed: onPressed,
      focusNode: focusNode,
      autofocus: autofocus,
      borderRadius: radius,
      semanticLabel: tooltip == null ? semanticLabel : null,
      tooltip: tooltip,
      showStateOverlay: false,
      child: icon,
      builder: (BuildContext context, Set<WidgetState> states, Widget? child) {
        Widget visual = TpStateOverlay(
          states: states,
          borderRadius: radius,
          child: ConstrainedBox(
            constraints: effective,
            child: Padding(
              padding: effectivePadding,
              child: Center(widthFactor: 1, heightFactor: 1, child: child),
            ),
          ),
        );
        if (!enabled) visual = Opacity(opacity: 0.4, child: visual);
        if (TpDensity.usesTouchTargets && !shrinkWrap) {
          final double target = TpDensity.minTouchTarget + adjust;
          visual = TpTapTarget(minSize: Size(target, target), child: visual);
        }
        return visual;
      },
    );

    if (tooltip != null) {
      button = TpTooltip(
        message: tooltip!,
        excludeFromSemantics: true,
        child: button,
      );
    }
    return button;
  }
}
