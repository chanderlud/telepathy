// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:telepathy/ui/ui.dart';

/// Custom Switch widget.
class CustomSwitch extends StatelessWidget {
  final bool value;
  final bool? disabled;
  final void Function(bool)? onChanged;

  const CustomSwitch(
      {super.key, required this.value, required this.onChanged, this.disabled});

  @override
  Widget build(BuildContext context) {
    return Transform.scale(
      scale: 0.85,
      child: Switch(
        value: value,
        onChanged: disabled == true ? null : onChanged,
        inactiveTrackColor: context.tp.colors.track,
        activeTrackColor: disabled == true
            ? context.tp.colors.track
            : context.tp.colors.accentHover,
      ),
    );
  }
}
