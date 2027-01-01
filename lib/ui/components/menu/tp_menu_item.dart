import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/menu/tp_context_menu.dart';
import 'package:telepathy/ui/components/menu/tp_menu_registry.dart';
import 'package:telepathy/ui/foundation/tp_platform.dart';
import 'package:telepathy/ui/foundation/tp_pressable.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// One row of a [TpContextMenu], [TpSelect] menu, or text-selection toolbar.
/// The menu closes before [onPressed] runs, and a null [onPressed] disables the
/// row.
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
  TpMenuRegistry? _registry;
  late final TpMenuEntry _entry = TpMenuEntry(_focusNode);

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
    final TpMenuRegistry? registry = TpMenuScope.maybeOf(context);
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
