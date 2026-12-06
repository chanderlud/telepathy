import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/foundation/tp_focus_ring.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// Builds a pressable's content for its current interaction states.
typedef TpStateWidgetBuilder = Widget Function(
    BuildContext context, Set<WidgetState> states, Widget? child);

/// The interaction base for every tappable Telepathy component.
///
/// Provides hover and press tints clipped to [borderRadius], the keyboard
/// focus ring, Enter/Space activation, click and basic cursors, and button
/// semantics. It replaces Material's InkWell: there is no ripple.
///
/// The pressable is enabled when any of [onPressed], [onLongPress], or
/// [onSecondaryTapUp] is set. Use [TpPressable.builder] when the content
/// itself changes with state (for example a button whose fill changes on
/// hover); set [showStateOverlay] to false if the builder draws its own
/// hover and press feedback.
class TpPressable extends StatefulWidget {
  const TpPressable({
    super.key,
    required Widget this.child,
    this.onPressed,
    this.onLongPress,
    this.onSecondaryTapDown,
    this.onSecondaryTapUp,
    this.borderRadius,
    this.semanticLabel,
    this.tooltip,
    this.selected,
    this.isButton = true,
    this.focusNode,
    this.autofocus = false,
    this.showStateOverlay = true,
    this.cursor,
  }) : builder = null;

  const TpPressable.builder({
    super.key,
    required TpStateWidgetBuilder this.builder,
    this.child,
    this.onPressed,
    this.onLongPress,
    this.onSecondaryTapDown,
    this.onSecondaryTapUp,
    this.borderRadius,
    this.semanticLabel,
    this.tooltip,
    this.selected,
    this.isButton = true,
    this.focusNode,
    this.autofocus = false,
    this.showStateOverlay = true,
    this.cursor,
  });

  final Widget? child;
  final TpStateWidgetBuilder? builder;
  final VoidCallback? onPressed;
  final VoidCallback? onLongPress;

  /// Secondary (right) button press, for context menus that open on press.
  final GestureTapDownCallback? onSecondaryTapDown;
  final GestureTapUpCallback? onSecondaryTapUp;

  /// Shape of the state overlay and focus ring. Defaults to the theme's
  /// large radius.
  final BorderRadius? borderRadius;

  /// Accessible label. Leave null when the child's own text is the label.
  final String? semanticLabel;

  /// Accessible tooltip, for components that show a [TpTooltip] around
  /// this pressable without their own semantics.
  final String? tooltip;

  /// Selection state for toggles and list items; null when the component is
  /// not selectable.
  final bool? selected;

  /// Whether to expose the button role to assistive technology.
  final bool isButton;
  final FocusNode? focusNode;
  final bool autofocus;
  final bool showStateOverlay;

  /// Cursor while enabled. Defaults to the click cursor.
  final MouseCursor? cursor;

  bool get enabled =>
      onPressed != null ||
      onLongPress != null ||
      onSecondaryTapDown != null ||
      onSecondaryTapUp != null;

  @override
  State<TpPressable> createState() => _TpPressableState();
}

class _TpPressableState extends State<TpPressable> {
  bool _hovered = false;
  bool _pressed = false;
  bool _focused = false;

  // Computed here instead of through FocusableActionDetector's highlight
  // callback, which does not report focus while a mouse is connected.
  bool get _focusHighlight =>
      _focused &&
      FocusManager.instance.highlightMode == FocusHighlightMode.traditional;

  @override
  void initState() {
    super.initState();
    FocusManager.instance.addHighlightModeListener(_onHighlightModeChanged);
  }

  @override
  void dispose() {
    FocusManager.instance.removeHighlightModeListener(_onHighlightModeChanged);
    super.dispose();
  }

  void _onHighlightModeChanged(FocusHighlightMode mode) {
    if (_focused && mounted) setState(() {});
  }

  late final Map<Type, Action<Intent>> _actions = <Type, Action<Intent>>{
    ActivateIntent: CallbackAction<ActivateIntent>(onInvoke: _activate),
    ButtonActivateIntent:
        CallbackAction<ButtonActivateIntent>(onInvoke: _activate),
  };

  Object? _activate(Intent intent) {
    widget.onPressed?.call();
    return null;
  }

  @override
  void didUpdateWidget(TpPressable oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!widget.enabled) {
      _hovered = false;
      _pressed = false;
    }
  }

  Set<WidgetState> get _states => <WidgetState>{
        if (!widget.enabled) WidgetState.disabled,
        if (widget.enabled && _hovered) WidgetState.hovered,
        if (widget.enabled && _pressed) WidgetState.pressed,
        if (_focusHighlight) WidgetState.focused,
        if (widget.selected == true) WidgetState.selected,
      };

  void _setPressed(bool value) {
    if (_pressed != value) setState(() => _pressed = value);
  }

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final BorderRadius radius =
        widget.borderRadius ?? BorderRadius.circular(theme.radii.lg);
    final Set<WidgetState> states = _states;
    final bool disableAnimations =
        MediaQuery.maybeDisableAnimationsOf(context) ?? false;

    Widget content = widget.builder != null
        ? widget.builder!(context, states, widget.child)
        : widget.child!;

    if (widget.showStateOverlay) {
      final Color overlay = states.contains(WidgetState.pressed)
          ? theme.colors.pressedOverlay
          : states.contains(WidgetState.hovered)
              ? theme.colors.hoverOverlay
              : theme.colors.transparent;
      content = TweenAnimationBuilder<Color?>(
        tween: ColorTween(end: overlay),
        duration: theme.motion
            .scaled(theme.motion.fast, disableAnimations: disableAnimations),
        builder: (BuildContext context, Color? color, Widget? child) {
          return DecoratedBox(
            position: DecorationPosition.foreground,
            decoration: BoxDecoration(color: color, borderRadius: radius),
            child: child,
          );
        },
        child: content,
      );
    }

    content = TpFocusRing(
      visible: _focusHighlight,
      borderRadius: radius,
      child: content,
    );

    return Semantics(
      container: true,
      button: widget.isButton,
      enabled: widget.enabled,
      selected: widget.selected,
      label: widget.semanticLabel,
      tooltip: widget.tooltip,
      child: FocusableActionDetector(
        enabled: widget.enabled,
        focusNode: widget.focusNode,
        autofocus: widget.autofocus,
        actions: _actions,
        onFocusChange: (bool focused) {
          if (_focused != focused) setState(() => _focused = focused);
        },
        // Hover is tracked directly, like InkWell did, so it keeps working
        // after touch input switches focus highlights to touch mode.
        child: MouseRegion(
          cursor: widget.enabled
              ? (widget.cursor ?? SystemMouseCursors.click)
              : SystemMouseCursors.basic,
          onEnter: (_) {
            if (!_hovered) setState(() => _hovered = true);
          },
          onExit: (_) {
            if (_hovered) setState(() => _hovered = false);
          },
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTapDown: widget.enabled ? (_) => _setPressed(true) : null,
            onTapUp: widget.enabled ? (_) => _setPressed(false) : null,
            onTapCancel: widget.enabled ? () => _setPressed(false) : null,
            onTap: widget.onPressed,
            onLongPress: widget.onLongPress,
            onSecondaryTapDown: widget.onSecondaryTapDown,
            onSecondaryTapUp: widget.onSecondaryTapUp,
            child: content,
          ),
        ),
      ),
    );
  }
}
