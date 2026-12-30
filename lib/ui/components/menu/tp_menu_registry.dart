import 'package:flutter/widgets.dart';

class TpMenuEntry {
  TpMenuEntry(this.node);

  final FocusNode node;
  String label = '';
  bool enabled = false;
  bool selected = false;
}

/// Tracks the rows mounted in one open menu so the keyboard handler can
/// move focus between them and match type-ahead against their labels.
class TpMenuRegistry {
  final List<TpMenuEntry> _entries = <TpMenuEntry>[];

  void add(TpMenuEntry entry) => _entries.add(entry);
  void remove(TpMenuEntry entry) => _entries.remove(entry);

  /// Rows in visual order (top to bottom, then left to right).
  List<TpMenuEntry> ordered() {
    final List<TpMenuEntry> mounted =
        _entries.where((e) => e.node.context != null).toList();
    mounted.sort((TpMenuEntry a, TpMenuEntry b) {
      final Rect ra = a.node.rect;
      final Rect rb = b.node.rect;
      final int byTop = ra.top.compareTo(rb.top);
      return byTop != 0 ? byTop : ra.left.compareTo(rb.left);
    });
    return mounted;
  }
}

class TpMenuScope extends InheritedWidget {
  const TpMenuScope({super.key, required this.registry, required super.child});

  final TpMenuRegistry registry;

  static TpMenuRegistry? maybeOf(BuildContext context) =>
      context.getInheritedWidgetOfExactType<TpMenuScope>()?.registry;

  @override
  bool updateShouldNotify(TpMenuScope oldWidget) =>
      registry != oldWidget.registry;
}
