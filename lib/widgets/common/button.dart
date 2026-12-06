// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:telepathy/ui/ui.dart';

/// Custom Button Widget.
class Button extends StatelessWidget {
  final String text;
  final VoidCallback onPressed;
  final double? width;
  final double? height;
  final bool disabled;
  final Color? disabledColor;
  final bool noSplash;

  const Button(
      {super.key,
      required this.text,
      required this.onPressed,
      this.width,
      this.height,
      this.disabled = false,
      this.disabledColor,
      this.noSplash = false});

  @override
  Widget build(BuildContext context) {
    Widget child;

    if (width == null || height == null) {
      child = Text(text);
    } else {
      child = SizedBox(
        width: width!,
        height: height,
        child: Center(child: Text(text)),
      );
    }

    return ElevatedButton(
      onPressed: disabled ? null : onPressed,
      style: ButtonStyle(
        splashFactory: noSplash ? NoSplash.splashFactory : null,
        backgroundColor: disabled
            ? WidgetStateProperty.all(disabledColor ?? TpLegacyColors.grey)
            : WidgetStateProperty.all(context.tp.colors.accent),
        foregroundColor: WidgetStateProperty.all(context.tp.colors.onAccent),
        overlayColor: disabled
            ? WidgetStateProperty.all(disabledColor ?? TpLegacyColors.grey)
            : WidgetStateProperty.all(context.tp.colors.accentHover),
        surfaceTintColor:
            WidgetStateProperty.all(context.tp.colors.transparent),
        mouseCursor: disabled
            ? WidgetStateProperty.all(SystemMouseCursors.basic)
            : WidgetStateProperty.all(SystemMouseCursors.click),
      ),
      child: child,
    );
  }
}
