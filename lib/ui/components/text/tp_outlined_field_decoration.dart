import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/text/tp_field_frame.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// The outline, the fill and the floating label around the text of an outlined
/// field, in the colors of its state.
class TpOutlinedFieldDecoration extends StatelessWidget {
  const TpOutlinedFieldDecoration({
    super.key,
    required this.label,
    required this.enabled,
    required this.focused,
    required this.hovering,
    required this.hasError,
    required this.errorColor,
    required this.lineHeight,
    required this.verticalPadding,
    required this.textScaler,
    required this.emptyLines,
    required this.minHeight,
    required this.inset,
    required this.float,
    required this.field,
  });

  final String? label;
  final bool enabled;
  final bool focused;
  final bool hovering;
  final bool hasError;
  final Color errorColor;

  /// Height of one line of the input text.
  final double lineHeight;
  final double verticalPadding;
  final TextScaler textScaler;

  /// How many lines an empty field shows.
  final int emptyLines;
  final double minHeight;

  /// Horizontal inset of the text inside the outline.
  final double inset;

  /// 0 while the label rests inside the field, 1 once it floats into the outline.
  final Animation<double> float;
  final Widget field;

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final Color borderColor = !enabled
        ? theme.colors.borderSubtle
        : hasError
            ? errorColor
            : focused
                ? theme.colors.accent
                : hovering
                    ? theme.colors.borderStrong
                    : theme.colors.borderMuted;
    final Color fill = hovering && !focused
        ? Color.alphaBlend(theme.colors.hoverOverlay, theme.colors.bgRaised)
        : theme.colors.bgRaised;
    final Color labelColor = !enabled
        ? theme.colors.textDisabled
        : hasError
            ? errorColor
            : focused
                ? theme.colors.accentText
                : theme.colors.textMuted;
    final TextStyle labelStyle = theme.type.base
        .merge(theme.type.input)
        .copyWith(height: 1, color: labelColor);
    final double labelHeight =
        textScaler.scale(labelStyle.fontSize!) * labelStyle.height!;

    // The resting label sits on the first line of an empty field.
    final double emptyInputHeight = lineHeight * emptyLines;
    final double emptyFieldHeight = (emptyInputHeight + 2 * verticalPadding)
        .clamp(minHeight, double.infinity);
    final double restTop = (emptyFieldHeight - emptyInputHeight) / 2 +
        (lineHeight - labelHeight) / 2;

    return AnimatedBuilder(
      animation: float,
      builder: (BuildContext context, Widget? child) {
        return TpFieldFrame(
          fill: fill,
          borderColor: borderColor,
          borderWidth: enabled && focused ? 2 : 1,
          label: label,
          labelStyle: labelStyle,
          floatProgress: theme.motion.standard.transform(float.value),
          restTop: restTop,
          inset: inset,
          child: child!,
        );
      },
      child: field,
    );
  }
}
