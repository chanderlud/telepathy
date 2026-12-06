import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:telepathy/ui/components/tp_context_menu.dart';
import 'package:telepathy/ui/components/tp_field_frame.dart';
import 'package:telepathy/ui/foundation/tp_pressable.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

bool _isDesktop(TargetPlatform platform) => switch (platform) {
      TargetPlatform.linux ||
      TargetPlatform.macOS ||
      TargetPlatform.windows =>
        true,
      _ => false,
    };

/// Horizontal inset of the selected value, as in the old DropdownMenu.
const double _kSelectInset = 16;

/// Space after the chevron slot.
const double _kChevronEndPadding = 4;

/// Space between the value and the chevron slot.
const double _kValueToChevronGap = 8;

/// Narrowest trigger when no width is given.
const double _kMinIntrinsicWidth = 112;

/// Horizontal space a menu row adds around its label when sizing a trigger
/// without a width, matching DropdownMenu's measurement.
const double _kEntryHorizontalExtent = 36;

/// Horizontal space added around the field label for the same measurement.
const double _kLabelHorizontalExtent = 16;

/// Width of the chevron slot: the size of the icon button DropdownMenu used,
/// 40 px at compact desktop density and 48 px on touch platforms.
double _chevronSlot(bool desktop) => desktop ? 40 : 48;

/// One choice in a [TpSelect].
@immutable
class TpSelectItem<T> {
  const TpSelectItem({
    required this.value,
    required this.label,
    this.enabled = true,
  });

  final T value;
  final String label;

  /// Whether the item can be picked. A disabled item can still be the
  /// current [TpSelect.value]: the trigger shows its label, and the menu
  /// shows it greyed out without the selected highlight.
  final bool enabled;
}

/// A dropdown: a field-styled trigger showing the current choice, and a
/// [TpContextMenu] of [items] below it.
///
/// Enter, Space, Down, or a click opens the menu with the current choice
/// focused; Up/Down move, typing jumps to a matching label, Enter or Space
/// picks, and Esc or a tap outside closes. Choosing an item shows it
/// immediately and calls [onSelected]; a new [value] from the parent
/// replaces the shown choice.
///
/// The trigger is 48 px tall on desktop and 56 px on touch platforms, the
/// sizes the Material DropdownMenu had. Without a [width] it is as wide as
/// its longest item (or its label, if longer) plus the chevron, again as
/// DropdownMenu measured itself.
class TpSelect<T> extends StatefulWidget {
  const TpSelect({
    super.key,
    required this.items,
    required this.value,
    required this.onSelected,
    this.label,
    this.width,
    this.enabled = true,
    this.focusNode,
  });

  final List<TpSelectItem<T>> items;

  /// The current choice, or null for none.
  final T? value;
  final ValueChanged<T>? onSelected;

  /// Field name, floating in the outline once a value is shown.
  final String? label;
  final double? width;
  final bool enabled;
  final FocusNode? focusNode;

  @override
  State<TpSelect<T>> createState() => _TpSelectState<T>();
}

class _TpSelectState<T> extends State<TpSelect<T>> {
  final MenuController _menu = MenuController();
  late T? _selected = widget.value;

  @override
  void didUpdateWidget(TpSelect<T> oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.value != oldWidget.value) _selected = widget.value;
    if (!widget.enabled && _menu.isOpen) _menu.close();
  }

  bool get _enabled => widget.enabled && widget.items.isNotEmpty;

  void _toggle() {
    if (_menu.isOpen) {
      _menu.close();
    } else {
      _menu.open();
    }
  }

  void _select(T value) {
    setState(() => _selected = value);
    widget.onSelected?.call(value);
  }

  KeyEventResult _handleTriggerKey(FocusNode node, KeyEvent event) {
    if (event is KeyUpEvent || !_enabled) return KeyEventResult.ignored;
    if (event.logicalKey == LogicalKeyboardKey.arrowDown && !_menu.isOpen) {
      _menu.open();
      return KeyEventResult.handled;
    }
    return KeyEventResult.ignored;
  }

  TextStyle _valueStyle(TpThemeData theme) =>
      theme.type.base.merge(theme.type.input);

  static double _textWidth(String text, TextStyle style, TextScaler scaler) {
    final TextPainter painter = TextPainter(
      text: TextSpan(text: text, style: style),
      textDirection: TextDirection.ltr,
      textScaler: scaler,
      maxLines: 1,
    )..layout();
    final double width = painter.width;
    painter.dispose();
    return width;
  }

  double _intrinsicWidth(
      TpThemeData theme, TextScaler textScaler, bool desktop) {
    final TextStyle entryStyle = theme.type.base.merge(theme.type.strong);
    double widest = 0;
    for (final TpSelectItem<T> item in widget.items) {
      final double entry = _textWidth(item.label, entryStyle, textScaler) +
          _kEntryHorizontalExtent;
      if (entry > widest) widest = entry;
    }
    if (widget.label != null) {
      final double label =
          _textWidth(widget.label!, _valueStyle(theme), textScaler) +
              _kLabelHorizontalExtent;
      if (label > widest) widest = label;
    }
    final double width = widest + _chevronSlot(desktop) + _kSelectInset;
    return width < _kMinIntrinsicWidth ? _kMinIntrinsicWidth : width;
  }

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final TextScaler textScaler = MediaQuery.textScalerOf(context);
    final bool desktop = _isDesktop(defaultTargetPlatform);
    final double height = desktop ? 48 : 56;
    final double width =
        widget.width ?? _intrinsicWidth(theme, textScaler, desktop);
    TpSelectItem<T>? selected;
    for (final TpSelectItem<T> item in widget.items) {
      if (item.value == _selected) {
        selected = item;
        break;
      }
    }

    return TpContextMenu(
      controller: _menu,
      matchAnchorWidth: true,
      minWidth: 0,
      menuChildren: <Widget>[
        for (final TpSelectItem<T> item in widget.items)
          TpMenuItem(
            label: item.label,
            selected: item.enabled && item.value == _selected,
            onPressed: item.enabled ? () => _select(item.value) : null,
          ),
      ],
      builder: (BuildContext context, MenuController controller, Widget? _) {
        final bool open = controller.isOpen;
        return Focus(
          canRequestFocus: false,
          skipTraversal: true,
          onKeyEvent: _handleTriggerKey,
          child: TpPressable.builder(
            focusNode: widget.focusNode,
            onPressed: _enabled ? _toggle : null,
            showStateOverlay: false,
            semanticLabel: widget.label,
            borderRadius: BorderRadius.circular(theme.radii.lg),
            builder: (BuildContext context, Set<WidgetState> states, _) {
              return _buildTrigger(
                theme: theme,
                states: states,
                open: open,
                selected: selected,
                width: width,
                height: height,
                desktop: desktop,
                textScaler: textScaler,
              );
            },
          ),
        );
      },
    );
  }

  Widget _buildTrigger({
    required TpThemeData theme,
    required Set<WidgetState> states,
    required bool open,
    required TpSelectItem<T>? selected,
    required double width,
    required double height,
    required bool desktop,
    required TextScaler textScaler,
  }) {
    final bool enabled = _enabled;
    final bool hovered = states.contains(WidgetState.hovered);
    final Color borderColor = !enabled
        ? theme.colors.borderSubtle
        : open
            ? theme.colors.accent
            : hovered
                ? theme.colors.textPrimary
                : theme.colors.borderStrong;
    final Color fill = hovered && !open
        ? Color.alphaBlend(theme.colors.hoverOverlay, theme.colors.bgRaised)
        : theme.colors.bgRaised;
    final Color labelColor = !enabled
        ? theme.colors.textDisabled
        : open
            // The lightened accent stays readable on the dark field fill.
            ? theme.colors.accentText
            : theme.colors.textMuted;
    final TextStyle labelStyle = theme.type.base
        .merge(theme.type.input)
        .copyWith(height: 1, color: labelColor);
    final double labelHeight = textScaler.scale(labelStyle.fontSize!);
    final Color contentColor =
        enabled ? theme.colors.textPrimary : theme.colors.textDisabled;
    final Duration duration = theme.motion.scaled(theme.motion.base,
        disableAnimations:
            MediaQuery.maybeDisableAnimationsOf(context) ?? false);

    final Widget row = Padding(
      padding: const EdgeInsetsDirectional.only(
          start: _kSelectInset, end: _kChevronEndPadding),
      child: Row(
        children: <Widget>[
          Expanded(
            child: ExcludeSemantics(
              child: Text(
                selected?.label ?? '',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: _valueStyle(theme).copyWith(color: contentColor),
                textScaler: textScaler,
              ),
            ),
          ),
          const SizedBox(width: _kValueToChevronGap),
          SizedBox(
            width: _chevronSlot(desktop),
            child: Center(
              child: SvgPicture.asset(
                open
                    ? 'assets/icons/DropdownUp.svg'
                    : 'assets/icons/DropdownDown.svg',
                width: 20,
                height: 20,
                excludeFromSemantics: true,
                colorFilter: ColorFilter.mode(contentColor, BlendMode.srcIn),
              ),
            ),
          ),
        ],
      ),
    );

    return Semantics(
      value: selected?.label,
      expanded: open,
      child: SizedBox(
        width: width,
        height: height,
        child: TweenAnimationBuilder<double>(
          tween: Tween<double>(end: selected != null || open ? 1 : 0),
          duration: duration,
          curve: theme.motion.standard,
          builder: (BuildContext context, double t, Widget? child) {
            return TpFieldFrame(
              fill: fill,
              borderColor: borderColor,
              borderWidth: open ? 2 : 1,
              label: widget.label,
              labelStyle: labelStyle,
              floatProgress: t,
              restTop: (height - labelHeight) / 2,
              inset: _kSelectInset,
              labelEndInset: _kValueToChevronGap +
                  _chevronSlot(desktop) +
                  _kChevronEndPadding,
              child: child!,
            );
          },
          child: SizedBox.expand(child: row),
        ),
      ),
    );
  }
}
