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

  /// No fill, danger label. Destructive actions beside a more likely one.
  dangerGhost,
}

/// A text button, 32 px tall on desktop with 48 px tap targets on touch
/// platforms. [width] and [height] only apply together, and size the label box
/// inside the padding. The box grows taller for a label that needs more lines.
class TpButton extends StatelessWidget {
  const TpButton({
    super.key,
    required this.label,
    required this.onPressed,
    this.semanticLabel,
    this.variant = TpButtonVariant.primary,
    this.width,
    this.height,
    this.expand = false,
    this.density,
    this.disabledColor,
    this.icon,
    this.focusNode,
    this.autofocus = false,
  });

  final String label;

  /// Read by assistive technology in place of [label], when the text alone does
  /// not say what the button acts on.
  final String? semanticLabel;

  /// Null disables the button.
  final VoidCallback? onPressed;
  final TpButtonVariant variant;
  final double? width;
  final double? height;

  /// Fill the available width, including inside a padded touch target.
  final bool expand;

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
    final bool ghost = variant == TpButtonVariant.ghost ||
        variant == TpButtonVariant.dangerGhost;
    final bool enabled = onPressed != null;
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
    final Color foreground = !enabled && disabledColor == null
        ? theme.colors.textMuted
        : ghost
            ? (variant == TpButtonVariant.dangerGhost
                ? theme.colors.dangerText
                : theme.colors.accentText)
            : theme.colors.onAccent;

    Widget label = Text(
      this.label,
      semanticsLabel: semanticLabel,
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
      label = ConstrainedBox(
        constraints: BoxConstraints(
            minWidth: width!, maxWidth: width!, minHeight: height!),
        child: Center(heightFactor: 1, child: label),
      );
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
          active: hovered || pressed,
          danger: danger,
          radius: radius,
        );
        Widget visual = TpStateOverlay(
          // Every variant's fill already changes on hover; only the press
          // tint is layered on top.
          states: states.difference(<WidgetState>{WidgetState.hovered}),
          borderRadius: radius,
          child: DecoratedBox(
            decoration: decoration,
            child: ConstrainedBox(
              constraints: BoxConstraints(
                minWidth: expand ? double.infinity : math.max(0, 64 + adjust),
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

  BoxDecoration _decoration({
    required TpThemeData theme,
    required bool enabled,
    required bool active,
    required Color danger,
    required BorderRadius radius,
  }) {
    final TpColors colors = theme.colors;
    final bool dangerGhost = variant == TpButtonVariant.dangerGhost;
    final bool ghost = variant == TpButtonVariant.ghost || dangerGhost;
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
      final Color hover =
          dangerGhost ? danger.withValues(alpha: 0.16) : colors.accentSoft;
      final Color edge =
          dangerGhost ? danger.withValues(alpha: 0.6) : colors.accentBorder;
      return BoxDecoration(
        color: active ? hover : colors.transparent,
        borderRadius: radius,
        border: Border.all(color: active ? edge : colors.transparent),
      );
    }
    final Color fill = variant == TpButtonVariant.danger
        ? (active ? Color.lerp(danger, const Color(0xFF000000), 0.1)! : danger)
        : (active ? colors.accentHover : colors.accent);
    return BoxDecoration(
      color: fill,
      borderRadius: radius,
    );
  }
}
