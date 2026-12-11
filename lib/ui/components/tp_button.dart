import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/foundation/tp_density.dart';
import 'package:telepathy/ui/foundation/tp_pressable.dart';
import 'package:telepathy/ui/foundation/tp_state_overlay.dart';
import 'package:telepathy/ui/theme/tp_colors.dart';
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
    this.icon,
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

  /// Optional leading icon, usually an 18 px TpIcon. It is tinted with the
  /// label color unless it sets its own.
  final Widget? icon;
  final FocusNode? focusNode;
  final bool autofocus;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final double adjust = (density ?? TpDensity.platformDefault).adjustment;
    final bool ghost = variant == TpButtonVariant.ghost;
    final bool enabled = onPressed != null;
    // Same paddings as the Material buttons this replaces, including their
    // narrower leading edge when an icon is present.
    final EdgeInsets basePadding = switch ((ghost, icon != null)) {
      (true, false) => const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
      (true, true) => const EdgeInsets.fromLTRB(12, 8, 16, 8),
      (false, false) => const EdgeInsets.symmetric(horizontal: 24),
      (false, true) => const EdgeInsets.fromLTRB(16, 0, 24, 0),
    };
    final double dx = math.max(0, adjust);
    final EdgeInsets padding = EdgeInsets.fromLTRB(
      basePadding.left + dx,
      math.max(0, basePadding.top + adjust),
      basePadding.right + dx,
      math.max(0, basePadding.bottom + adjust),
    );
    final BorderRadius radius = BorderRadius.circular(theme.radii.lg);
    final Color danger = theme.colors.danger;
    final Duration duration = theme.motion.scaled(theme.motion.fast,
        disableAnimations:
            MediaQuery.maybeDisableAnimationsOf(context) ?? false);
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
    if (icon != null) {
      label = Row(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          IconTheme.merge(
            data: IconThemeData(color: foreground, size: 18),
            child: icon!,
          ),
          const SizedBox(width: 8),
          Flexible(child: label),
        ],
      );
    }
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
        final bool hovered = states.contains(WidgetState.hovered);
        final bool pressed = states.contains(WidgetState.pressed);
        final BoxDecoration decoration = _decoration(
          theme: theme,
          enabled: enabled,
          hovered: hovered && !pressed,
          active: hovered || pressed,
          danger: danger,
          radius: radius,
        );
        Widget visual = TpStateOverlay(
          // Every variant's fill already changes on hover; only the press
          // tint is layered on top.
          states: states.difference(<WidgetState>{WidgetState.hovered}),
          borderRadius: radius,
          child: AnimatedContainer(
            duration: duration,
            curve: theme.motion.standard,
            decoration: decoration,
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

  /// Accent and danger buttons are lit from above: the fill brightens
  /// toward the top and settles on the variant's color at the bottom, under
  /// a light hairline. They glow in their own color while hovered. Ghost
  /// buttons pick up an accent wash and outline on hover.
  BoxDecoration _decoration({
    required TpThemeData theme,
    required bool enabled,
    required bool hovered,
    required bool active,
    required Color danger,
    required BorderRadius radius,
  }) {
    final TpColors colors = theme.colors;
    final bool ghost = variant == TpButtonVariant.ghost;
    if (!enabled) {
      return BoxDecoration(
        color: disabledColor ?? (ghost ? null : colors.bgRaised),
        borderRadius: radius,
        border: ghost && disabledColor == null
            ? null
            : Border.all(color: colors.borderSubtle),
      );
    }
    if (ghost) {
      return BoxDecoration(
        color: active ? colors.accentSoft : colors.transparent,
        borderRadius: radius,
        border: Border.all(
            color: active ? colors.accentBorder : colors.transparent),
      );
    }
    final Color base =
        variant == TpButtonVariant.danger ? danger : colors.accent;
    const Color white = Color(0xFFFFFFFF);
    return BoxDecoration(
      borderRadius: radius,
      gradient: LinearGradient(
        begin: Alignment.topCenter,
        end: Alignment.bottomCenter,
        colors: <Color>[
          Color.lerp(base, white, active ? 0.24 : 0.14)!,
          active ? Color.lerp(base, white, 0.06)! : base,
        ],
      ),
      border: Border.all(color: const Color(0x2EFFFFFF)),
      boxShadow: <BoxShadow>[
        BoxShadow(
          color: base.withValues(alpha: hovered ? 0.45 : 0.18),
          blurRadius: hovered ? 16 : 6,
          offset: Offset(0, hovered ? 4 : 2),
        ),
      ],
    );
  }
}
