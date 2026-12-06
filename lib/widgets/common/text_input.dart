// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:telepathy/ui/ui.dart';

/// Themed single-line text field with optional error-state styling.
class TextInput extends StatelessWidget {
  final String labelText;
  final String? hintText;
  final TextEditingController controller;
  final bool? obscureText;
  final bool? enabled;
  final FocusNode? focusNode;
  final bool? autofocus;
  final int? maxLines;
  final void Function(String)? onChanged;
  final void Function(String)? onSubmitted;

  /// Renders a built-in error message and tints the outline/label so the
  /// error state stays visible at rest and on hover. Mutually exclusive
  /// with [error].
  final String? errorText;

  /// Escape hatch for callers that need to render an arbitrary widget
  /// (e.g. rich `Text` with inline links). When supplied, no error-state
  /// tinting is applied.
  final Widget? error;

  const TextInput(
      {super.key,
      required this.labelText,
      this.hintText,
      required this.controller,
      this.obscureText,
      this.enabled,
      this.focusNode,
      this.autofocus,
      this.maxLines,
      this.onChanged,
      this.onSubmitted,
      this.errorText,
      this.error})
      : assert(errorText == null || error == null,
            'errorText and error are mutually exclusive');

  @override
  Widget build(BuildContext context) {
    final errorColor = context.tp.colors.dangerText;
    final errorHoverColor = Color.lerp(errorColor, TpLegacyColors.black, 0.16)!;

    final errorTextStyle = errorText == null
        ? null
        : WidgetStateTextStyle.resolveWith((Set<WidgetState> states) {
            return TextStyle(
              color: states.contains(WidgetState.hovered)
                  ? errorHoverColor
                  : errorColor,
            );
          });

    final InputBorder border = errorText == null
        ? const OutlineInputBorder(
            borderRadius: BorderRadius.all(Radius.circular(10.0)),
          )
        : WidgetStateInputBorder.resolveWith((Set<WidgetState> states) {
            final hovered = states.contains(WidgetState.hovered);
            final focused = states.contains(WidgetState.focused);
            return OutlineInputBorder(
              borderRadius: const BorderRadius.all(Radius.circular(10.0)),
              borderSide: BorderSide(
                color: hovered ? errorHoverColor : errorColor,
                width: focused ? 2 : 1,
              ),
            );
          });

    return TextField(
      controller: controller,
      obscureText: obscureText ?? false,
      enabled: enabled,
      focusNode: focusNode,
      autofocus: autofocus ?? false,
      maxLines: obscureText == true ? 1 : (maxLines ?? 1),
      onChanged: onChanged,
      onSubmitted: onSubmitted,
      decoration: InputDecoration(
        labelText: labelText,
        hintText: hintText,
        hintStyle: TextStyle(
            fontSize: 13,
            fontStyle: FontStyle.normal,
            color: context.tp.colors.textHint,
            fontWeight: FontWeight.w600),
        fillColor: context.tp.colors.bgRaised,
        filled: true,
        errorText: errorText,
        error: error,
        labelStyle: errorTextStyle,
        floatingLabelStyle: errorTextStyle,
        border: border,
        contentPadding: const EdgeInsets.all(10.0),
      ),
    );
  }
}
