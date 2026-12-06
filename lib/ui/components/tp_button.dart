import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/foundation/tp_density.dart';
import 'package:telepathy/ui/foundation/tp_pressable.dart';
import 'package:telepathy/ui/foundation/tp_state_overlay.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

enum TpButtonVariant {
  /// Accent fill, white label. The default action.
  primary,

  /// No fill, accent label. Secondary actions such as "Cancel".
  ghost,

  /// Danger fill, white label. Destructive actions.
  danger,
}

/// A text button.
///
/// Sizes follow the platform density: 32 px tall on desktop and 48 px tap
/// targets on touch platforms, with 24 px (12 px for [TpButtonVariant.ghost])
/// horizontal padding. When both [width] and [height] are given they size
/// the label box inside the padding, the way the app's previous Button did.
class TpButton extends StatelessWidget {
  const TpButton({
    super.key,
    required this.label,
    required this.onPressed,
    this.variant = TpButtonVariant.primary,
    this.width,
    this.height,
    this.density,
    this.disabledColor,
    this.focusNode,
    this.autofocus = false,
  });

  final String label;

  /// Null disables the button.
  final VoidCallback? onPressed;
  final TpButtonVariant variant;
  final double? width;
  final double? height;

  /// Defaults to [TpDensity.platformDefault].
  final TpDensity? density;

  /// Fill used while disabled. When null a disabled button gets a neutral
  /// raised fill (none for ghost buttons) and a muted label.
  final Color? disabledColor;
  final FocusNode? focusNode;
  final bool autofocus;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final double adjust = (density ?? TpDensity.platformDefault).adjustment;
    final bool ghost = variant == TpButtonVariant.ghost;
    final bool enabled = onPressed != null;
    final EdgeInsets basePadding = ghost
        ? const EdgeInsets.symmetric(horizontal: 12, vertical: 8)
        : const EdgeInsets.symmetric(horizontal: 24);
    final EdgeInsets padding = EdgeInsets.symmetric(
      horizontal: basePadding.left + math.max(0, adjust),
      vertical: math.max(0, basePadding.top + adjust),
    );
    final BorderRadius radius = BorderRadius.circular(theme.radii.lg);
    final Color danger = theme.colors.danger;
    final Color foreground = !enabled && disabledColor == null
        ? theme.colors.textMuted
        : ghost
            ? theme.colors.accentText
            : theme.colors.onAccent;

    Widget label = Text(
      this.label,
      textAlign: TextAlign.center,
      style: theme.type.strong.copyWith(color: foreground),
    );
    if (width != null && height != null) {
      label =
          SizedBox(width: width, height: height, child: Center(child: label));
    }

    final Widget button = TpPressable.builder(
      onPressed: onPressed,
      focusNode: focusNode,
      autofocus: autofocus,
      borderRadius: radius,
      showStateOverlay: false,
      child: label,
      builder: (BuildContext context, Set<WidgetState> states, Widget? child) {
        final bool active = states.contains(WidgetState.hovered) ||
            states.contains(WidgetState.pressed);
        final Color? fill = !enabled
            ? (disabledColor ?? (ghost ? null : theme.colors.bgRaised))
            : switch (variant) {
                TpButtonVariant.ghost => null,
                TpButtonVariant.primary =>
                  active ? theme.colors.accentHover : theme.colors.accent,
                TpButtonVariant.danger => active
                    ? Color.lerp(danger, const Color(0xFF000000), 0.1)
                    : danger,
              };
        Widget visual = TpStateOverlay(
          // The primary and danger fills already change on hover; only the
          // press tint is layered on top of them.
          states: ghost
              ? states
              : states.difference(<WidgetState>{WidgetState.hovered}),
          borderRadius: radius,
          child: DecoratedBox(
            decoration: BoxDecoration(
              color: fill,
              borderRadius: radius,
            ),
            child: ConstrainedBox(
              constraints: BoxConstraints(
                minWidth: math.max(0, 64 + adjust),
                minHeight: math.max(0, 40 + adjust),
              ),
              child: Padding(
                padding: padding,
                child: Center(widthFactor: 1, heightFactor: 1, child: child),
              ),
            ),
          ),
        );
        if (TpDensity.usesTouchTargets) {
          final double target = TpDensity.minTouchTarget + adjust;
          visual = TpTapTarget(minSize: Size(target, target), child: visual);
        }
        return visual;
      },
    );
    return button;
  }
}
