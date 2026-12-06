import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// Draws the hover and press tint over [child] for the given [states],
/// clipped to [borderRadius]. Components that pad their hit area beyond
/// their visible shape (touch targets) use this directly so the tint only
/// covers the visible part.
class TpStateOverlay extends StatelessWidget {
  const TpStateOverlay({
    super.key,
    required this.states,
    required this.borderRadius,
    required this.child,
  });

  final Set<WidgetState> states;
  final BorderRadius borderRadius;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final bool reduceMotion =
        MediaQuery.maybeDisableAnimationsOf(context) ?? false;
    final Color overlay = states.contains(WidgetState.disabled)
        ? theme.colors.transparent
        : states.contains(WidgetState.pressed)
            ? theme.colors.pressedOverlay
            : states.contains(WidgetState.hovered)
                ? theme.colors.hoverOverlay
                : theme.colors.transparent;
    return TweenAnimationBuilder<Color?>(
      tween: ColorTween(end: overlay),
      duration: theme.motion
          .scaled(theme.motion.fast, disableAnimations: reduceMotion),
      builder: (BuildContext context, Color? color, Widget? child) {
        return DecoratedBox(
          position: DecorationPosition.foreground,
          decoration: BoxDecoration(color: color, borderRadius: borderRadius),
          child: child,
        );
      },
      child: child,
    );
  }
}

/// Centers [child] inside a [minSize] square layout box, like Material's
/// padded tap targets, so the surrounding layout keeps its dimensions.
class TpTapTarget extends StatelessWidget {
  const TpTapTarget({super.key, required this.minSize, required this.child});

  final Size minSize;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    return ConstrainedBox(
      constraints:
          BoxConstraints(minWidth: minSize.width, minHeight: minSize.height),
      child: Center(widthFactor: 1, heightFactor: 1, child: child),
    );
  }
}
