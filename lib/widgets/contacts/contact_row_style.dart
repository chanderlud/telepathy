import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';

/// The card behind a contact or room row in the contacts list.
BoxDecoration contactRowDecoration(
  TpThemeData theme, {
  required Set<WidgetState> states,
  required bool live,
  required BorderRadius radius,
}) {
  final TpColors colors = theme.colors;
  final bool hovered = states.contains(WidgetState.hovered);
  return BoxDecoration(
    color: live
        ? Color.alphaBlend(colors.accentSoft, colors.bgRaised)
        : colors.bgRaised,
    borderRadius: radius,
    border: Border.all(
      color: live
          ? colors.accentBorder
          : hovered
              ? colors.borderHover
              : colors.borderDefault,
    ),
    boxShadow: <BoxShadow>[
      BoxShadow(
        color: hovered ? colors.shadow : colors.transparent,
        blurRadius: 10,
        offset: const Offset(0, 3),
      ),
    ],
  );
}
