import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';

/// The card behind a contact or room row in the contacts list.
///
/// Rows rest as raised cards with a hairline edge. Hover brightens the edge
/// and lifts the card; a row with a live or ringing call carries an accent
/// wash and outline so it stands out from the rest of the list.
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
