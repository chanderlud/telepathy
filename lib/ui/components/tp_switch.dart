import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/foundation/tp_density.dart';
import 'package:telepathy/ui/foundation/tp_pressable.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// An on/off switch: a 44 x 26 pill track with a 20 px knob that slides
/// over 150 ms. It occupies the same 60 px wide layout box as the switch
/// it replaces (40 px tall on desktop, 48 px on touch platforms).
class TpSwitch extends StatelessWidget {
  const TpSwitch({
    super.key,
    required this.value,
    required this.onChanged,
    this.semanticLabel,
    this.density,
    this.focusNode,
  });

  final bool value;

  /// Null disables the switch.
  final ValueChanged<bool>? onChanged;
  final String? semanticLabel;
  final TpDensity? density;
  final FocusNode? focusNode;

  static const double trackWidth = 44;
  static const double trackHeight = 26;
  static const double knobSize = 20;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final bool enabled = onChanged != null;
    final double adjust = (density ?? TpDensity.platformDefault).adjustment;
    final bool reduceMotion =
        MediaQuery.maybeDisableAnimationsOf(context) ?? false;
    final Duration duration =
        theme.motion.scaled(theme.motion.base, disableAnimations: reduceMotion);
    final BorderRadius pill = BorderRadius.circular(trackHeight / 2);

    // One node carries the label, the toggled state, and the tap action.
    return MergeSemantics(
      child: Semantics(
        toggled: value,
        child: TpPressable.builder(
          onPressed: enabled ? () => onChanged!(!value) : null,
          focusNode: focusNode,
          isButton: false,
          semanticLabel: semanticLabel,
          borderRadius: pill,
          showStateOverlay: false,
          builder: (BuildContext context, Set<WidgetState> states, Widget? _) {
            final bool hovered = states.contains(WidgetState.hovered);
            final Color track = value && enabled
                ? theme.colors.accentHover
                : theme.colors.track;
            Widget visual = AnimatedContainer(
              duration: duration,
              width: trackWidth,
              height: trackHeight,
              padding: const EdgeInsets.all((trackHeight - knobSize) / 2),
              decoration: BoxDecoration(
                color: track,
                borderRadius: pill,
              ),
              foregroundDecoration: BoxDecoration(
                color: hovered ? theme.colors.hoverOverlay : null,
                borderRadius: pill,
              ),
              child: AnimatedAlign(
                duration: duration,
                curve: theme.motion.standard,
                alignment: value ? Alignment.centerRight : Alignment.centerLeft,
                child: Container(
                  width: knobSize,
                  height: knobSize,
                  decoration: const BoxDecoration(
                    color: Color(0xFFFFFFFF),
                    shape: BoxShape.circle,
                  ),
                ),
              ),
            );
            if (!enabled) visual = Opacity(opacity: 0.4, child: visual);
            return SizedBox(
              width: 60,
              height: TpDensity.minTouchTarget + adjust,
              child: Center(child: visual),
            );
          },
        ),
      ),
    );
  }
}
