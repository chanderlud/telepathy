import 'dart:async';

import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/menu/tp_menu_layout.dart';
import 'package:telepathy/ui/components/menu/tp_menu_panel.dart';
import 'package:telepathy/ui/components/menu/tp_menu_registry.dart';

/// How long typed characters accumulate into one type-ahead query.
const Duration _kTypeAheadReset = Duration(milliseconds: 1000);

class TpMenuOverlay extends StatefulWidget {
  const TpMenuOverlay({
    super.key,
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
  State<TpMenuOverlay> createState() => _TpMenuOverlayState();
}

class _TpMenuOverlayState extends State<TpMenuOverlay> {
  final TpMenuRegistry _registry = TpMenuRegistry();
  String _typed = '';
  Timer? _typeAheadTimer;

  @override
  void initState() {
    super.initState();
    SchedulerBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      final List<TpMenuEntry> entries = _registry.ordered();
      final TpMenuEntry? initial =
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
    final List<TpMenuEntry> enabled =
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
    final List<TpMenuEntry> enabled =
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
        final TpMenuEntry entry = enabled[(start + i) % enabled.length];
        if (pattern.hasMatch(entry.label.toLowerCase())) {
          entry.node.requestFocus();
          return;
        }
      }
    }
  }

  /// Label starts come first, then rows that only match at a later word.
  void _cycleToMatch(String needle, List<TpMenuEntry> enabled, int current) {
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
            child: TpMenuScope(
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
        delegate: TpMenuLayout(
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
