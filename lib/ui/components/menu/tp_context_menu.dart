import 'dart:async';

import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/menu/tp_menu_item.dart';
import 'package:telepathy/ui/components/menu/tp_menu_overlay.dart';
import 'package:telepathy/ui/components/menu/tp_menu_panel.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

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

/// A popup menu, opened below its anchor or at a local position with the
/// [MenuController] that [builder] receives. Use [showTpContextMenu] for a
/// global pointer position.
///
/// Opened from the keyboard, the menu focuses the selected or first enabled
/// row. Opened with the pointer, it shows no focus ring until a key is pressed.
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
        return TpMenuOverlay(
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

/// Opens a [TpContextMenu] at [globalPosition], such as a right-click position.
/// The future completes when the menu closes.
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
