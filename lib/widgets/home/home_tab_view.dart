import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';

/// One page of a [HomeTabView]: its tab header and its content.
class HomeTab {
  const HomeTab({required this.tab, required this.child});

  final TpTab tab;
  final Widget child;
}

/// Tabbed pages used to show the call controls and the chat in a single
/// column on narrow layouts, on one panel like the wide layout's.
class HomeTabView extends StatelessWidget {
  const HomeTabView({super.key, required this.tabs});

  final List<HomeTab> tabs;

  @override
  Widget build(BuildContext context) {
    return Flexible(
      fit: FlexFit.loose,
      child: TpSurface(
        accentEdge: true,
        child: TpTabs(
          // The Material tab bar this replaced was 50 px tall (a 26 px icon
          // with 12 px padding), with its indicator on the bottom edge.
          headerHeight: 50,
          tabs: <TpTab>[for (final HomeTab tab in tabs) tab.tab],
          children: <Widget>[for (final HomeTab tab in tabs) tab.child],
        ),
      ),
    );
  }
}
