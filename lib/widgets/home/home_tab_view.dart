import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';

/// One page of a [HomeTabView]: its tab header, its content, and the
/// background shown behind the whole view while it is selected.
class HomeTab {
  const HomeTab({
    required this.tab,
    required this.child,
    required this.background,
  });

  final TpTab tab;
  final Widget child;
  final Color background;
}

/// Tabbed pages used to show the call controls and the chat in a single
/// column on narrow layouts.
class HomeTabView extends StatefulWidget {
  const HomeTabView({super.key, required this.tabs});

  final List<HomeTab> tabs;

  @override
  State<HomeTabView> createState() => HomeTabViewState();
}

class HomeTabViewState extends State<HomeTabView> {
  int _index = 0;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    return Flexible(
      fit: FlexFit.loose,
      child: Container(
        decoration: BoxDecoration(
          color: widget.tabs[_index].background,
          borderRadius: BorderRadius.circular(theme.radii.lg),
        ),
        child: TpTabs(
          headerDecoration: BoxDecoration(
            color: theme.colors.bgPanel,
            borderRadius:
                BorderRadius.vertical(top: Radius.circular(theme.radii.lg)),
          ),
          // The header was 50 px tall before (a 26 px icon tab bar with
          // 12 px padding); 48 + 2 keeps the pages where they were.
          headerPadding: const EdgeInsets.symmetric(vertical: 1),
          onChanged: (int index) => setState(() => _index = index),
          tabs: <TpTab>[for (final HomeTab tab in widget.tabs) tab.tab],
          children: <Widget>[for (final HomeTab tab in widget.tabs) tab.child],
        ),
      ),
    );
  }
}
