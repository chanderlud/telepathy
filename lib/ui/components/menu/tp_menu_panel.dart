import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// The surface of every menu and text toolbar.
class TpMenuPanel extends StatelessWidget {
  const TpMenuPanel({
    super.key,
    required this.children,
    this.axis = Axis.vertical,
    this.minWidth = 0,
    this.background,
  });

  final List<Widget> children;

  /// [Axis.vertical] for context menus and selects, [Axis.horizontal] for the
  /// touch text-selection toolbar.
  final Axis axis;

  /// Minimum width of a vertical panel, including its padding.
  final double minWidth;

  /// Surface color. Defaults to the theme's overlay background.
  final Color? background;

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final BorderRadius radius = BorderRadius.circular(theme.radii.lg);
    final bool vertical = axis == Axis.vertical;

    Widget content = vertical
        ? IntrinsicWidth(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: children,
            ),
          )
        : SingleChildScrollView(
            scrollDirection: Axis.horizontal,
            child: Row(mainAxisSize: MainAxisSize.min, children: children),
          );

    if (vertical) {
      content = SingleChildScrollView(
        padding: EdgeInsets.all(theme.space.sm),
        child: content,
      );
    }

    return ConstrainedBox(
      constraints: BoxConstraints(minWidth: minWidth),
      child: DecoratedBox(
        decoration: BoxDecoration(
          color: background ?? theme.colors.bgOverlay,
          borderRadius: radius,
          border: Border.all(color: theme.colors.borderDefault),
          boxShadow: <BoxShadow>[
            BoxShadow(
              color: theme.colors.shadow,
              blurRadius: 20,
              offset: const Offset(0, 8),
            ),
          ],
        ),
        child: ClipRRect(
          borderRadius: radius,
          // Menus live in the overlay, outside any page text style, so set
          // the complete style here.
          child: DefaultTextStyle(
            style: theme.type.base.copyWith(color: theme.colors.textPrimary),
            child: content,
          ),
        ),
      ),
    );
  }
}

/// A thin separator between groups of menu rows.
class TpMenuDivider extends StatelessWidget {
  const TpMenuDivider({super.key});

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    return Padding(
      padding: EdgeInsets.symmetric(vertical: theme.space.xs),
      child: SizedBox(
        height: 1,
        child: ColoredBox(color: theme.colors.borderSubtle),
      ),
    );
  }
}
