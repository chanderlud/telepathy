import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// A rounded label surface for member names and similar tags.
class TpChip extends StatelessWidget {
  const TpChip({
    super.key,
    required this.child,
    this.padding = const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
    this.outlined = false,
  });

  final Widget child;
  final EdgeInsetsGeometry padding;

  /// Adds a subtle outline, for chips placed on surfaces of the same color.
  final bool outlined;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    return Container(
      padding: padding,
      decoration: BoxDecoration(
        color: theme.colors.bgRaised,
        borderRadius: BorderRadius.circular(theme.radii.chip),
        border: Border.all(
          color:
              outlined ? theme.colors.borderHover : theme.colors.borderSubtle,
        ),
      ),
      child: child,
    );
  }
}
