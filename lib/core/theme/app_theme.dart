// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:telepathy/ui/ui.dart';

/// Material [ThemeData] for the Material widgets that remain during the
/// design-system migration.
///
/// Every value comes from [TpThemeData], so the Material theme and the
/// Telepathy tokens cannot drift apart. This class goes away with the last
/// Material widget (see
/// docs/plans/2026-12-06-001-refactor-custom-ui-design-system-plan.md).
class AppTheme {
  /// The Material text roles the app uses, built from [TpTypography].
  static final TextTheme textTheme = textThemeFrom(const TpTypography());

  /// Maps [type] onto the Material text roles. Only size and weight are
  /// passed: ThemeData fills in color and font family, and Material's
  /// typography geometry supplies the spacing and line heights that the
  /// complete [TpTypography] roles already mirror.
  static TextTheme textThemeFrom(TpTypography type) {
    return TextTheme(
      titleLarge: _sizeAndWeight(type.heading),
      titleMedium: _sizeAndWeight(type.subheading),
      labelLarge: _sizeAndWeight(type.strong),
      bodyMedium: _sizeAndWeight(type.body),
      bodySmall: _sizeAndWeight(type.small),
    );
  }

  static TextStyle _sizeAndWeight(TextStyle style) {
    return TextStyle(fontSize: style.fontSize, fontWeight: style.fontWeight);
  }

  /// The dark theme for a [primaryColor] accent and its [secondaryColor]
  /// hover shade (both ARGB ints, as stored in preferences).
  static ThemeData dark(
    BuildContext context, {
    required int primaryColor,
    required int secondaryColor,
  }) {
    return fromTokens(
      context,
      TpThemeData.dark(
        accent: Color(primaryColor),
        accentHover: Color(secondaryColor),
      ),
    );
  }

  /// Derives the Material theme from [tokens].
  static ThemeData fromTokens(BuildContext context, TpThemeData tokens) {
    final TpColors colors = tokens.colors;
    final colorScheme = ColorScheme.dark(
      primary: colors.accent,
      secondary: colors.accentHover,
      brightness: Brightness.dark,
      surface: colors.bgApp,
      secondaryContainer: colors.bgPanel,
      tertiaryContainer: colors.bgRaised,
      surfaceDim: colors.bgSunken,
      error: colors.dangerText,
      outline: colors.outline,
    );

    return ThemeData(
      fontFamily: TpTypography.fontFamily,
      textTheme: textThemeFrom(tokens.type),
      dialogTheme: DialogThemeData(
        surfaceTintColor: colors.bgRaised,
      ),
      sliderTheme: SliderThemeData(
        showValueIndicator: ShowValueIndicator.onDrag,
        overlayColor: colors.transparent,
        trackShape: CustomTrackShape(),
        inactiveTrackColor: colors.bgSunken,
        activeTrackColor: colors.accent,
        mouseCursor: WidgetStateMouseCursor.clickable,
      ),
      colorScheme: colorScheme,
      switchTheme: SwitchThemeData(
        trackOutlineWidth: WidgetStateProperty.all(0),
        trackOutlineColor: WidgetStateProperty.all(colors.transparent),
        overlayColor: WidgetStateProperty.all(colors.transparent),
        thumbColor: WidgetStateProperty.resolveWith((states) {
          if (!states.contains(WidgetState.disabled) &&
              states.contains(WidgetState.selected) &&
              states.contains(WidgetState.hovered)) {
            return colors.bgSunken;
          }

          // TODO(design-system): [context] sits above MaterialApp, so this
          // always reads Material's fallback theme instead of Telepathy's.
          // Kept as-is so the thumb renders exactly as before; TpSwitch
          // replaces the Material switch and removes this lookup.
          return Theme.of(context).tabBarTheme.indicatorColor;
        }),
        mouseCursor: WidgetStateMouseCursor.clickable,
      ),
      iconButtonTheme: const IconButtonThemeData(
        style: ButtonStyle(
          mouseCursor: WidgetStateMouseCursor.clickable,
        ),
      ),
      elevatedButtonTheme: const ElevatedButtonThemeData(
        style: ButtonStyle(
          mouseCursor: WidgetStateMouseCursor.clickable,
        ),
      ),
      menuButtonTheme: const MenuButtonThemeData(
        style: ButtonStyle(
          mouseCursor: WidgetStateMouseCursor.clickable,
        ),
      ),
      dropdownMenuTheme: DropdownMenuThemeData(
        menuStyle: MenuStyle(
          backgroundColor: WidgetStateProperty.all(colors.bgPanel),
          surfaceTintColor: WidgetStateProperty.all(colors.bgPanel),
        ),
      ),
    );
  }
}

/// Removes the padding from a Slider.
class CustomTrackShape extends RoundedRectSliderTrackShape {
  @override
  Rect getPreferredRect({
    required RenderBox parentBox,
    Offset offset = Offset.zero,
    required SliderThemeData sliderTheme,
    bool isEnabled = false,
    bool isDiscrete = false,
  }) {
    final trackHeight = sliderTheme.trackHeight;
    final trackLeft = offset.dx;
    final trackTop = offset.dy + (parentBox.size.height - trackHeight!) / 2;
    final trackWidth = parentBox.size.width;
    return Rect.fromLTWH(trackLeft, trackTop, trackWidth, trackHeight);
  }
}
