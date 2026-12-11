import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/foundation/tp_platform.dart';
import 'package:telepathy/ui/foundation/tp_pressable.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// How long typed characters accumulate into one type-ahead query.
const Duration _kTypeAheadReset = Duration(milliseconds: 1000);

/// Gap between an anchor and the menu it opens.
const double _kMenuAnchorGap = 4;

/// Distance a menu keeps from the edges of the overlay.
const double _kMenuScreenPadding = 8;

/// Keys held as modifiers; they do not count as opening a menu by keyboard.
final Set<LogicalKeyboardKey> _kModifierKeys = <LogicalKeyboardKey>{
  LogicalKeyboardKey.shiftLeft,
  LogicalKeyboardKey.shiftRight,
  LogicalKeyboardKey.controlLeft,
  LogicalKeyboardKey.controlRight,
  LogicalKeyboardKey.altLeft,
  LogicalKeyboardKey.altRight,
  LogicalKeyboardKey.metaLeft,
  LogicalKeyboardKey.metaRight,
};

/// The surface every Telepathy menu and text toolbar draws on: a flat panel
/// with a 1 px subtle border and the default 10 px radius.
///
/// Menus use the large radius rather than the 5 px of the old attachment
/// dialog so they match fields, buttons, and dialogs; rows inside use the
/// small radius so the hover tint stays concentric with the panel corner.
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
          border: Border.all(color: theme.colors.borderSubtle),
          boxShadow: <BoxShadow>[
            BoxShadow(
              color: theme.colors.scrim.withValues(alpha: 0.25),
              blurRadius: 12,
              offset: const Offset(0, 4),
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

/// One row of a [TpContextMenu], [TpSelect] menu, or text-selection toolbar.
///
/// Activating the row closes the enclosing menu before [onPressed] runs, so a
/// failing callback never leaves a stale menu on screen. The row is disabled
/// when [onPressed] is null.
class TpMenuItem extends StatefulWidget {
  const TpMenuItem({
    super.key,
    required this.label,
    this.onPressed,
    this.leading,
    this.destructive = false,
    this.selected = false,
  });

  final String label;
  final VoidCallback? onPressed;

  /// Optional 16 px icon shown before the label.
  final Widget? leading;

  /// Draws the label in the danger text color (for example "Delete").
  final bool destructive;

  /// Highlights the row as the current value (used by [TpSelect]).
  final bool selected;

  @override
  State<TpMenuItem> createState() => _TpMenuItemState();
}

class _TpMenuItemState extends State<TpMenuItem> {
  final FocusNode _focusNode = FocusNode(debugLabel: 'TpMenuItem');
  _TpMenuRegistry? _registry;
  late final _TpMenuEntry _entry = _TpMenuEntry(_focusNode);

  @override
  void initState() {
    super.initState();
    _focusNode.addListener(_revealWhenFocused);
  }

  /// Keeps the keyboard-focused row visible in a menu that scrolls.
  void _revealWhenFocused() {
    if (_focusNode.hasPrimaryFocus && mounted) {
      Scrollable.maybeOf(context)?.position.ensureVisible(
            context.findRenderObject()!,
            alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
          );
      Scrollable.maybeOf(context)?.position.ensureVisible(
            context.findRenderObject()!,
            alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtStart,
          );
    }
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final _TpMenuRegistry? registry = _TpMenuScope.maybeOf(context);
    if (registry != _registry) {
      _registry?.remove(_entry);
      _registry = registry;
      _registry?.add(_entry);
    }
    _syncEntry();
  }

  @override
  void didUpdateWidget(TpMenuItem oldWidget) {
    super.didUpdateWidget(oldWidget);
    _syncEntry();
  }

  void _syncEntry() {
    _entry
      ..label = widget.label
      ..enabled = widget.onPressed != null
      ..selected = widget.selected;
  }

  @override
  void dispose() {
    _registry?.remove(_entry);
    _focusNode.removeListener(_revealWhenFocused);
    _focusNode.dispose();
    super.dispose();
  }

  void _activate() {
    MenuController.maybeOf(context)?.close();
    widget.onPressed?.call();
  }

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final bool enabled = widget.onPressed != null;
    final bool desktop = tpIsDesktop(defaultTargetPlatform);
    final Color labelColor = !enabled
        ? theme.colors.textDisabled
        : widget.destructive
            ? theme.colors.dangerText
            : theme.colors.textPrimary;

    final Widget label = Text(
      widget.label,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: TextStyle(color: labelColor),
    );

    Widget row = widget.leading == null
        ? label
        : Row(
            mainAxisSize: MainAxisSize.min,
            children: <Widget>[
              IconTheme.merge(
                data: IconThemeData(size: 16, color: labelColor),
                child: SizedBox.square(
                    dimension: 16, child: Center(child: widget.leading)),
              ),
              SizedBox(width: theme.space.md),
              Flexible(child: label),
            ],
          );

    row = ConstrainedBox(
      constraints: BoxConstraints(minHeight: desktop ? 32 : 48),
      child: Padding(
        padding: EdgeInsets.symmetric(
          horizontal: desktop ? theme.space.base : theme.space.lg,
          vertical: theme.space.sm,
        ),
        child: Align(
          alignment: AlignmentDirectional.centerStart,
          widthFactor: 1,
          heightFactor: 1,
          child: row,
        ),
      ),
    );

    final BorderRadius radius = BorderRadius.circular(theme.radii.sm);
    return TpPressable.builder(
      focusNode: _focusNode,
      onPressed: enabled ? _activate : null,
      selected: widget.selected,
      semanticLabel: null,
      borderRadius: radius,
      // Rows paint their own fill: the shared hover overlay is too faint
      // to track the pointer on the lighter menu surface.
      showStateOverlay: false,
      child: row,
      builder: (BuildContext context, Set<WidgetState> states, Widget? row) {
        Color fill = widget.selected
            ? theme.colors.menuSelected
            : theme.colors.transparent;
        if (states.contains(WidgetState.pressed)) {
          fill = Color.alphaBlend(theme.colors.pressedOverlay,
              Color.alphaBlend(theme.colors.menuHighlight, fill));
        } else if (states.contains(WidgetState.hovered) ||
            states.contains(WidgetState.focused)) {
          fill = Color.alphaBlend(theme.colors.menuHighlight, fill);
        }
        return DecoratedBox(
          decoration: BoxDecoration(color: fill, borderRadius: radius),
          child: row,
        );
      },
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

/// A popup menu built on [RawMenuAnchor].
///
/// Use [builder] (or [child]) for the anchor; call the [MenuController] it
/// receives to open the menu below the anchor, or at a local position with
/// MenuController.open(position: ...). To open a menu at a global pointer
/// position without an anchor widget, use [showTpContextMenu].
///
/// While open, the first enabled row (or the [TpMenuItem.selected] row) has
/// focus when the menu was opened from the keyboard; a menu opened with the
/// pointer focuses the menu itself, so no row shows a focus ring until the
/// keyboard is used. Up/Down and Home/End move between enabled rows and
/// wrap, typing jumps to a row with a word starting with the typed text,
/// and Esc or an outside tap closes the menu. If focus is still in the menu
/// when it closes, focus returns to the control that had it before opening.
class TpContextMenu extends StatefulWidget {
  const TpContextMenu({
    super.key,
    required this.menuChildren,
    this.controller,
    this.builder,
    this.child,
    this.onOpen,
    this.onClose,
    this.minWidth = 140,
    this.matchAnchorWidth = false,
    this.background,
    this.useRootOverlay = false,
  });

  /// The rows: [TpMenuItem]s, optionally separated by [TpMenuDivider]s.
  final List<Widget> menuChildren;
  final MenuController? controller;
  final RawMenuAnchorChildBuilder? builder;
  final Widget? child;
  final VoidCallback? onOpen;
  final VoidCallback? onClose;

  /// Minimum menu width (ignored when [matchAnchorWidth] is set).
  final double minWidth;

  /// Makes the menu exactly as wide as its anchor, as a select does.
  final bool matchAnchorWidth;

  /// Menu surface. Defaults to the theme's overlay background.
  final Color? background;
  final bool useRootOverlay;

  @override
  State<TpContextMenu> createState() => _TpContextMenuState();
}

class _TpContextMenuState extends State<TpContextMenu> {
  MenuController? _ownController;
  FocusNode? _focusBeforeOpen;
  final FocusScopeNode _menuScope =
      FocusScopeNode(debugLabel: 'TpContextMenu', skipTraversal: true);

  MenuController get _controller =>
      widget.controller ?? (_ownController ??= MenuController());

  @override
  void dispose() {
    _menuScope.dispose();
    super.dispose();
  }

  void _handleOpen() {
    _focusBeforeOpen = FocusManager.instance.primaryFocus;
    // A key that is still down opened the menu (Enter, Space, Down, or a
    // shortcut); a pointer opens it with no keys held.
    _openedFromKeyboard = HardwareKeyboard.instance.logicalKeysPressed
        .any((LogicalKeyboardKey key) => !_kModifierKeys.contains(key));
    widget.onOpen?.call();
  }

  bool _openedFromKeyboard = false;

  void _handleClose() {
    final FocusNode? previous = _focusBeforeOpen;
    _focusBeforeOpen = null;
    // Only hand focus back when it is still inside the menu; a click that
    // closed the menu by focusing something else keeps that focus.
    if (previous != null && _menuScope.hasFocus) {
      previous.requestFocus();
    }
    widget.onClose?.call();
  }

  @override
  Widget build(BuildContext context) {
    return RawMenuAnchor(
      controller: _controller,
      onOpen: _handleOpen,
      onClose: _handleClose,
      useRootOverlay: widget.useRootOverlay,
      builder: widget.builder,
      overlayBuilder: (BuildContext context, RawMenuOverlayInfo info) {
        return _TpMenuOverlay(
          info: info,
          controller: _controller,
          scopeNode: _menuScope,
          focusInitialItem: _openedFromKeyboard,
          minWidth: widget.minWidth,
          matchAnchorWidth: widget.matchAnchorWidth,
          background: widget.background,
          children: widget.menuChildren,
        );
      },
      child: widget.child,
    );
  }
}

/// Opens a modal [TpContextMenu] at [globalPosition], such as a right-click
/// position. An outside pointer-down or system back dismisses the menu.
/// The returned future completes when the menu closes.
Future<void> showTpContextMenu({
  required BuildContext context,
  required Offset globalPosition,
  required List<Widget> menuChildren,
  double minWidth = 140,
}) {
  return showGeneralDialog<void>(
    context: context,
    barrierDismissible: true,
    barrierLabel: 'Dismiss menu',
    barrierColor: context.tp.colors.transparent,
    transitionDuration: Duration.zero,
    anchorPoint: globalPosition,
    pageBuilder: (context, animation, secondaryAnimation) => _PointerMenu(
      globalPosition: globalPosition,
      menuChildren: menuChildren,
      minWidth: minWidth,
    ),
  );
}

class _PointerMenu extends StatefulWidget {
  const _PointerMenu({
    required this.globalPosition,
    required this.menuChildren,
    required this.minWidth,
  });

  final Offset globalPosition;
  final List<Widget> menuChildren;
  final double minWidth;

  @override
  State<_PointerMenu> createState() => _PointerMenuState();
}

class _PointerMenuState extends State<_PointerMenu> {
  final MenuController _controller = MenuController();

  @override
  void initState() {
    super.initState();
    SchedulerBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      final RenderBox anchor = context.findRenderObject()! as RenderBox;
      _controller.open(position: anchor.globalToLocal(widget.globalPosition));
    });
  }

  @override
  Widget build(BuildContext context) {
    final ModalRoute<void> route = ModalRoute.of<void>(context)!;
    return TpContextMenu(
      controller: _controller,
      minWidth: widget.minWidth,
      menuChildren: widget.menuChildren,
      onClose: () {
        if (route.isActive) route.navigator!.removeRoute(route);
      },
      // Outside the panel, the route itself receives the entire pointer gesture.
      child: Listener(
        behavior: HitTestBehavior.opaque,
        onPointerDown: (_) => _controller.close(),
        child: const SizedBox.expand(),
      ),
    );
  }
}

class _TpMenuOverlay extends StatefulWidget {
  const _TpMenuOverlay({
    required this.info,
    required this.controller,
    required this.scopeNode,
    required this.focusInitialItem,
    required this.minWidth,
    required this.matchAnchorWidth,
    required this.background,
    required this.children,
  });

  final RawMenuOverlayInfo info;
  final MenuController controller;
  final FocusScopeNode scopeNode;
  final bool focusInitialItem;
  final double minWidth;
  final bool matchAnchorWidth;
  final Color? background;
  final List<Widget> children;

  @override
  State<_TpMenuOverlay> createState() => _TpMenuOverlayState();
}

class _TpMenuOverlayState extends State<_TpMenuOverlay> {
  final _TpMenuRegistry _registry = _TpMenuRegistry();
  String _typed = '';
  Timer? _typeAheadTimer;

  @override
  void initState() {
    super.initState();
    SchedulerBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      final List<_TpMenuEntry> entries = _registry.ordered();
      final _TpMenuEntry? initial =
          entries.where((e) => e.enabled && e.selected).firstOrNull ??
              entries.where((e) => e.enabled).firstOrNull;
      if (initial != null && widget.focusInitialItem) {
        initial.node.requestFocus();
      } else {
        widget.scopeNode.requestFocus();
      }
    });
  }

  @override
  void dispose() {
    _typeAheadTimer?.cancel();
    super.dispose();
  }

  void _move(int Function(int current, int count) next) {
    final List<_TpMenuEntry> enabled =
        _registry.ordered().where((e) => e.enabled).toList();
    if (enabled.isEmpty) return;
    final int current = enabled.indexWhere((e) => e.node.hasPrimaryFocus);
    if (current < 0) {
      // Nothing focused yet (menu opened with the pointer): start from the
      // selected row if there is one.
      final int selected = enabled.indexWhere((e) => e.selected);
      if (selected >= 0) {
        enabled[selected].node.requestFocus();
        return;
      }
    }
    final int index = next(current, enabled.length);
    enabled[index.clamp(0, enabled.length - 1)].node.requestFocus();
  }

  void _typeAhead(String character) {
    _typeAheadTimer?.cancel();
    _typeAheadTimer = Timer(_kTypeAheadReset, () => _typed = '');
    final String query = (_typed + character).toLowerCase();
    final bool repeat =
        query.length > 1 && query.split('').every((String c) => c == query[0]);
    _typed = query;
    final List<_TpMenuEntry> enabled =
        _registry.ordered().where((e) => e.enabled).toList();
    if (enabled.isEmpty) return;
    final int current = enabled.indexWhere((e) => e.node.hasPrimaryFocus);
    // A repeated character cycles through every matching row. A fresh
    // character or a longer query searches from the current row.
    if (repeat) {
      _cycleToMatch(query[0], enabled, current);
      return;
    }
    final String needle = query;
    final RegExp labelPrefix = RegExp('^${RegExp.escape(needle)}');
    final RegExp wordPrefix = RegExp(
      '(?:^|[^\\p{L}\\p{M}\\p{N}_])${RegExp.escape(needle)}',
      unicode: true,
    );
    final int start =
        (needle.length == 1) ? current + 1 : current.clamp(0, enabled.length);
    // A label prefix wins over a word prefix, whatever the row order.
    for (final RegExp pattern in <RegExp>[labelPrefix, wordPrefix]) {
      for (int i = 0; i < enabled.length; i++) {
        final _TpMenuEntry entry = enabled[(start + i) % enabled.length];
        if (pattern.hasMatch(entry.label.toLowerCase())) {
          entry.node.requestFocus();
          return;
        }
      }
    }
  }

  /// Moves from the focused row to the next row matching a repeated
  /// [needle]: label starts first, then rows that only match at a later
  /// word, each in list order, and around again.
  void _cycleToMatch(String needle, List<_TpMenuEntry> enabled, int current) {
    final RegExp labelPrefix = RegExp('^${RegExp.escape(needle)}');
    final RegExp wordPrefix = RegExp(
      '(?:^|[^\\p{L}\\p{M}\\p{N}_])${RegExp.escape(needle)}',
      unicode: true,
    );
    final List<int> labels = <int>[];
    final List<int> words = <int>[];
    for (int i = 0; i < enabled.length; i++) {
      final String label = enabled[i].label.toLowerCase();
      if (labelPrefix.hasMatch(label)) {
        labels.add(i);
      } else if (wordPrefix.hasMatch(label)) {
        words.add(i);
      }
    }
    final List<int> ranked = <int>[...labels, ...words];
    if (ranked.isEmpty) return;
    final int at = ranked.indexOf(current);
    enabled[ranked[(at + 1) % ranked.length]].node.requestFocus();
  }

  KeyEventResult _handleKey(FocusNode node, KeyEvent event) {
    if (event is KeyUpEvent) return KeyEventResult.ignored;
    final LogicalKeyboardKey key = event.logicalKey;
    if (key == LogicalKeyboardKey.arrowDown) {
      _move((int c, int n) => c < 0 ? 0 : (c + 1) % n);
      return KeyEventResult.handled;
    }
    if (key == LogicalKeyboardKey.arrowUp) {
      _move((int c, int n) => c < 0 ? n - 1 : (c - 1 + n) % n);
      return KeyEventResult.handled;
    }
    if (key == LogicalKeyboardKey.home) {
      _move((int c, int n) => 0);
      return KeyEventResult.handled;
    }
    if (key == LogicalKeyboardKey.end) {
      _move((int c, int n) => n - 1);
      return KeyEventResult.handled;
    }
    if (key == LogicalKeyboardKey.tab) {
      widget.controller.close();
      return KeyEventResult.handled;
    }
    final String? character = event.character;
    final HardwareKeyboard keyboard = HardwareKeyboard.instance;
    if (character != null &&
        character.trim().isNotEmpty &&
        character.runes.every((int r) => r >= 0x20 && r != 0x7F) &&
        !keyboard.isControlPressed &&
        !keyboard.isMetaPressed &&
        !keyboard.isAltPressed) {
      _typeAhead(character);
      return KeyEventResult.handled;
    }
    return KeyEventResult.ignored;
  }

  @override
  Widget build(BuildContext context) {
    final RawMenuOverlayInfo info = widget.info;
    // The key handler sits above the scope so it also sees keys while the
    // scope itself (rather than a row) has focus.
    final Widget panel = TapRegion(
      groupId: info.tapRegionGroupId,
      onTapOutside: (PointerDownEvent event) => widget.controller.close(),
      child: Focus(
        canRequestFocus: false,
        skipTraversal: true,
        onKeyEvent: _handleKey,
        child: FocusScope(
          node: widget.scopeNode,
          child: Actions(
            actions: <Type, Action<Intent>>{
              DismissIntent: DismissMenuAction(controller: widget.controller),
            },
            child: _TpMenuScope(
              registry: _registry,
              child: TpMenuPanel(
                minWidth: widget.matchAnchorWidth ? 0 : widget.minWidth,
                background: widget.background,
                children: widget.children,
              ),
            ),
          ),
        ),
      ),
    );

    return ConstrainedBox(
      constraints: BoxConstraints.loose(info.overlaySize),
      child: CustomSingleChildLayout(
        delegate: _TpMenuLayout(
          anchorRect: info.anchorRect,
          position: info.position,
          matchAnchorWidth: widget.matchAnchorWidth,
          padding: MediaQuery.paddingOf(context),
        ),
        child: panel,
      ),
    );
  }
}

/// Places a menu below its anchor (or at a pointer position), flipping
/// above or to the left when it would leave the overlay.
class _TpMenuLayout extends SingleChildLayoutDelegate {
  _TpMenuLayout({
    required this.anchorRect,
    required this.position,
    required this.matchAnchorWidth,
    required this.padding,
  });

  final Rect anchorRect;
  final Offset? position;
  final bool matchAnchorWidth;
  final EdgeInsets padding;

  Rect _bounds(Size size) => Rect.fromLTRB(
        padding.left + _kMenuScreenPadding,
        padding.top + _kMenuScreenPadding,
        size.width - padding.right - _kMenuScreenPadding,
        size.height - padding.bottom - _kMenuScreenPadding,
      );

  @override
  BoxConstraints getConstraintsForChild(BoxConstraints constraints) {
    final Rect bounds = _bounds(constraints.biggest);
    final double maxWidth = bounds.width.clamp(0, double.infinity);
    final double maxHeight = bounds.height.clamp(0, double.infinity);
    if (matchAnchorWidth) {
      final double width = anchorRect.width.clamp(0, maxWidth);
      return BoxConstraints(
          minWidth: width, maxWidth: width, maxHeight: maxHeight);
    }
    return BoxConstraints(maxWidth: maxWidth, maxHeight: maxHeight);
  }

  @override
  Offset getPositionForChild(Size size, Size childSize) {
    final Rect bounds = _bounds(size);
    double x;
    double y;
    if (position != null) {
      final Offset point = anchorRect.topLeft + position!;
      x = point.dx + childSize.width > bounds.right
          ? point.dx - childSize.width
          : point.dx;
      y = point.dy + childSize.height > bounds.bottom
          ? point.dy - childSize.height
          : point.dy;
    } else {
      x = anchorRect.left;
      final double below = anchorRect.bottom + _kMenuAnchorGap;
      final double above = anchorRect.top - _kMenuAnchorGap - childSize.height;
      y = below + childSize.height > bounds.bottom && above >= bounds.top
          ? above
          : below;
    }
    x = x.clamp(bounds.left,
        (bounds.right - childSize.width).clamp(bounds.left, double.infinity));
    y = y.clamp(bounds.top,
        (bounds.bottom - childSize.height).clamp(bounds.top, double.infinity));
    return Offset(x, y);
  }

  @override
  bool shouldRelayout(_TpMenuLayout oldDelegate) =>
      anchorRect != oldDelegate.anchorRect ||
      position != oldDelegate.position ||
      matchAnchorWidth != oldDelegate.matchAnchorWidth ||
      padding != oldDelegate.padding;
}

class _TpMenuEntry {
  _TpMenuEntry(this.node);

  final FocusNode node;
  String label = '';
  bool enabled = false;
  bool selected = false;
}

/// Tracks the rows mounted in one open menu so the keyboard handler can
/// move focus between them and match type-ahead against their labels.
class _TpMenuRegistry {
  final List<_TpMenuEntry> _entries = <_TpMenuEntry>[];

  void add(_TpMenuEntry entry) => _entries.add(entry);
  void remove(_TpMenuEntry entry) => _entries.remove(entry);

  /// Rows in visual order (top to bottom, then left to right).
  List<_TpMenuEntry> ordered() {
    final List<_TpMenuEntry> mounted =
        _entries.where((e) => e.node.context != null).toList();
    mounted.sort((_TpMenuEntry a, _TpMenuEntry b) {
      final Rect ra = a.node.rect;
      final Rect rb = b.node.rect;
      final int byTop = ra.top.compareTo(rb.top);
      return byTop != 0 ? byTop : ra.left.compareTo(rb.left);
    });
    return mounted;
  }
}

class _TpMenuScope extends InheritedWidget {
  const _TpMenuScope({required this.registry, required super.child});

  final _TpMenuRegistry registry;

  static _TpMenuRegistry? maybeOf(BuildContext context) =>
      context.getInheritedWidgetOfExactType<_TpMenuScope>()?.registry;

  @override
  bool updateShouldNotify(_TpMenuScope oldWidget) =>
      registry != oldWidget.registry;
}
