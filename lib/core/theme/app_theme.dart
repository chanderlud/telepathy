// ignore: deprecated_member_use
import 'package:flutter/material.dart';

class AppTheme {
  static const TextTheme textTheme = TextTheme(
    titleLarge: TextStyle(fontSize: 20, fontWeight: FontWeight.w700),
    titleMedium: TextStyle(fontSize: 16, fontWeight: FontWeight.w600),
    labelLarge: TextStyle(fontSize: 14, fontWeight: FontWeight.w600),
    bodyMedium: TextStyle(fontSize: 14, fontWeight: FontWeight.w400),
    bodySmall: TextStyle(fontSize: 12, fontWeight: FontWeight.w400),
  );

  static ThemeData dark(
    BuildContext context, {
    required int primaryColor,
    required int secondaryColor,
  }) {
    final colorScheme = ColorScheme.dark(
      primary: Color(primaryColor),
      secondary: Color(secondaryColor),
      brightness: Brightness.dark,
      surface: const Color(0xFF222425),
      secondaryContainer: const Color(0xFF191919),
      tertiaryContainer: const Color(0xFF27292A),
      surfaceDim: const Color(0xFF121212),
    );

    return ThemeData(
      fontFamily: 'Nunito',
      textTheme: textTheme,
      dialogTheme: const DialogThemeData(
        surfaceTintColor: Color(0xFF27292A),
      ),
      sliderTheme: SliderThemeData(
        showValueIndicator: ShowValueIndicator.onDrag,
        overlayColor: Colors.transparent,
        trackShape: CustomTrackShape(),
        inactiveTrackColor: const Color(0xFF121212),
        activeTrackColor: Color(primaryColor),
        tickMarkShape: SliderTickMarkShape.noTickMark,
        mouseCursor: WidgetStateMouseCursor.clickable,
      ),
      colorScheme: colorScheme,
      switchTheme: SwitchThemeData(
        trackOutlineWidth: WidgetStateProperty.all(0),
        trackOutlineColor: WidgetStateProperty.all(Colors.transparent),
        overlayColor: WidgetStateProperty.all(Colors.transparent),
        thumbColor: WidgetStateProperty.resolveWith((states) {
          if (!states.contains(WidgetState.disabled) &&
              states.contains(WidgetState.selected) &&
              states.contains(WidgetState.hovered)) {
            return colorScheme.surfaceDim;
          }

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
          backgroundColor: WidgetStateProperty.all(const Color(0xFF191919)),
          surfaceTintColor: WidgetStateProperty.all(const Color(0xFF191919)),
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
