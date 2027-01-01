import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';

/// One page of a [HomeTabView]: its tab header and its content.
class HomeTab {
  const HomeTab({required this.tab, required this.child});

  final TpTab tab;
  final Widget child;
}

/// Tabbed pages used to show the call controls and the chat in a single
/// column on narrow layouts, and beside the contacts on short ones.
class HomeTabView extends StatelessWidget {
  const HomeTabView({
    super.key,
    required this.tabs,
    this.pageController,
    this.showHeader = true,
  });

  final List<HomeTab> tabs;
  final PageController? pageController;
  final bool showHeader;

  @override
  Widget build(BuildContext context) {
    return Flexible(
      fit: FlexFit.loose,
      child: TpSurface(
        child: TpTabs(
          pageController: pageController,
          headerHeight: 50,
          showHeader: showHeader,
          tabs: <TpTab>[for (final HomeTab tab in tabs) tab.tab],
          children: <Widget>[for (final HomeTab tab in tabs) tab.child],
        ),
      ),
    );
  }
}
