import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// A circular avatar of [radius] holding a centered [child]. The fill
/// defaults to the accent color.
class TpAvatar extends StatelessWidget {
  const TpAvatar({
    super.key,
    required this.radius,
    required this.child,
    this.backgroundColor,
  });

  final double radius;
  final Widget child;
  final Color? backgroundColor;

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    return Container(
      width: radius * 2,
      height: radius * 2,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: backgroundColor ?? theme.colors.accent,
        shape: BoxShape.circle,
      ),
      child: child,
    );
  }
}
