import 'package:flutter/semantics.dart' show SemanticsRole;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/tp_icon.dart';
import 'package:telepathy/ui/foundation/tp_pressable.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// One tab header: an icon from [TpIcons] and its accessible label.
class TpTab {
  const TpTab({required this.icon, required this.label});

  final String icon;
  final String label;
}

/// Icon tabs over swipeable pages.
///
/// The header is 48 px tall: equal-width tabs with a 3 px accent bar that
/// slides under the selected icon as the pages move. Left and Right arrow
/// keys move between tabs while one is focused.
class TpTabs extends StatefulWidget {
  const TpTabs({
    super.key,
    required this.tabs,
    required this.children,
    this.onChanged,
    this.headerDecoration,
    this.headerPadding = EdgeInsets.zero,
    this.headerHeight = defaultHeaderHeight,
  });

  final List<TpTab> tabs;
  final List<Widget> children;

  /// Called when the selected page changes, by tap, key, or swipe.
  final ValueChanged<int>? onChanged;
  final Decoration? headerDecoration;
  final EdgeInsetsGeometry headerPadding;

  /// Height of the tab row, excluding [headerPadding]. The indicator sits
  /// at its bottom edge.
  final double headerHeight;

  static const double defaultHeaderHeight = 48;

  @override
  State<TpTabs> createState() => _TpTabsState();
}

class _TpTabsState extends State<TpTabs> {
  final PageController _pages = PageController();
  late final List<FocusNode> _focusNodes = List<FocusNode>.generate(
      widget.tabs.length, (int i) => FocusNode(debugLabel: 'TpTab $i'));
  int _index = 0;

  @override
  void initState() {
    super.initState();
    assert(widget.tabs.length == widget.children.length,
        'TpTabs needs one child page per tab');
  }

  @override
  void dispose() {
    _pages.dispose();
    for (final FocusNode node in _focusNodes) {
      node.dispose();
    }
    super.dispose();
  }

  void _select(int index) {
    if (index < 0 || index >= widget.tabs.length) return;
    final bool reduceMotion =
        MediaQuery.maybeDisableAnimationsOf(context) ?? false;
    final theme = context.tp;
    if (reduceMotion) {
      _pages.jumpToPage(index);
    } else {
      _pages.animateToPage(index,
          duration: theme.motion.medium, curve: theme.motion.enter);
    }
  }

  void _onPageChanged(int index) {
    setState(() => _index = index);
    widget.onChanged?.call(index);
  }

  KeyEventResult _onKey(int index, KeyEvent event) {
    if (event is! KeyDownEvent) return KeyEventResult.ignored;
    final int? target = switch (event.logicalKey) {
      LogicalKeyboardKey.arrowRight => index + 1,
      LogicalKeyboardKey.arrowLeft => index - 1,
      _ => null,
    };
    if (target == null || target < 0 || target >= widget.tabs.length) {
      return KeyEventResult.ignored;
    }
    _focusNodes[target].requestFocus();
    _select(target);
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final int count = widget.tabs.length;

    final Widget header = Container(
      decoration: widget.headerDecoration,
      padding: widget.headerPadding,
      child: SizedBox(
        height: widget.headerHeight,
        child: Semantics(
          role: SemanticsRole.tabBar,
          container: true,
          explicitChildNodes: true,
          child: Stack(
            children: <Widget>[
              Row(
                children: <Widget>[
                  for (int i = 0; i < count; i++)
                    Expanded(
                      // The tab role, selection, label, and tap action must share
                      // one semantics node.
                      child: MergeSemantics(
                        child: Semantics(
                          role: SemanticsRole.tab,
                          selected: i == _index,
                          child: Focus(
                            canRequestFocus: false,
                            skipTraversal: true,
                            onKeyEvent: (FocusNode _, KeyEvent e) =>
                                _onKey(i, e),
                            child: TpPressable(
                              onPressed: () => _select(i),
                              focusNode: _focusNodes[i],
                              semanticLabel: widget.tabs[i].label,
                              borderRadius:
                                  BorderRadius.circular(theme.radii.md),
                              child: SizedBox.expand(
                                child: Center(
                                  child: TpIcon(
                                    widget.tabs[i].icon,
                                    color: i == _index
                                        ? theme.colors.accentText
                                        : theme.colors.textMuted,
                                  ),
                                ),
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                ],
              ),
              Positioned.fill(
                child: IgnorePointer(
                  child: AnimatedBuilder(
                    animation: _pages,
                    builder: (BuildContext context, Widget? _) {
                      final double page =
                          _pages.hasClients && _pages.position.haveDimensions
                              ? (_pages.page ?? _index.toDouble())
                              : _index.toDouble();
                      return CustomPaint(
                        painter: _IndicatorPainter(
                          page: page,
                          count: count,
                          color: theme.colors.accent,
                          glow: theme.colors.accentGlow,
                        ),
                      );
                    },
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );

    return Column(
      children: <Widget>[
        header,
        Flexible(
          child: PageView(
            controller: _pages,
            onPageChanged: _onPageChanged,
            children: <Widget>[
              for (int i = 0; i < count; i++)
                Semantics(
                    role: SemanticsRole.tabPanel, child: widget.children[i]),
            ],
          ),
        ),
      ],
    );
  }
}

class _IndicatorPainter extends CustomPainter {
  _IndicatorPainter({
    required this.page,
    required this.count,
    required this.color,
    required this.glow,
  });

  final double page;
  final int count;
  final Color color;
  final Color glow;

  static const double width = 40;
  static const double height = 3;

  @override
  void paint(Canvas canvas, Size size) {
    final double tabWidth = size.width / count;
    final double cx = tabWidth * (page + 0.5);
    final RRect bar = RRect.fromRectAndCorners(
      Rect.fromLTWH(cx - width / 2, size.height - height, width, height),
      topLeft: const Radius.circular(height),
      topRight: const Radius.circular(height),
    );
    // A soft glow rises from the bar, like light from a lit edge.
    canvas.drawRRect(
      bar.inflate(1),
      Paint()
        ..color = glow
        ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 5),
    );
    canvas.drawRRect(bar, Paint()..color = color);
  }

  @override
  bool shouldRepaint(_IndicatorPainter old) =>
      old.page != page ||
      old.count != count ||
      old.color != color ||
      old.glow != glow;
}
