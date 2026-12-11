import 'package:flutter/gestures.dart'
    show DragStartBehavior, PointerDeviceKind, kTouchSlop;
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/foundation/tp_density.dart';
import 'package:telepathy/ui/foundation/tp_pressable.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// An on/off switch: a 44 x 26 pill track with a 20 px knob that slides
/// over 150 ms. It occupies the same 60 px wide layout box as the switch
/// it replaces (40 px tall on desktop, 48 px on touch platforms).
class TpSwitch extends StatefulWidget {
  const TpSwitch({
    super.key,
    required this.value,
    required this.onChanged,
    this.semanticLabel,
    this.density,
    this.focusNode,
  });

  final bool value;

  /// Null disables the switch.
  final ValueChanged<bool>? onChanged;
  final String? semanticLabel;
  final TpDensity? density;
  final FocusNode? focusNode;

  static const double trackWidth = 44;
  static const double trackHeight = 26;
  static const double knobSize = 20;

  @override
  State<TpSwitch> createState() => _TpSwitchState();
}

class _TpSwitchState extends State<TpSwitch> {
  static const double _thumbTravel = TpSwitch.trackWidth - TpSwitch.trackHeight;

  /// The devices that drag the thumb. A trackpad pan is a scroll.
  static const Set<PointerDeviceKind> _dragDevices = <PointerDeviceKind>{
    PointerDeviceKind.touch,
    PointerDeviceKind.mouse,
    PointerDeviceKind.stylus,
    PointerDeviceKind.invertedStylus,
    PointerDeviceKind.unknown,
  };

  /// Where the knob is during a drag, or null at rest.
  double? _dragPosition;

  /// How far the pointer has travelled along the track in this drag.
  double _dragTravel = 0;

  /// Where the press started, and whether the pointer has left it since.
  Offset? _pressOrigin;
  bool _leftPress = false;

  void _handleDragStart(DragStartDetails details) {
    setState(() {
      _dragPosition = widget.value ? 1 : 0;
      _dragTravel = 0;
      _pressOrigin = details.globalPosition;
      _leftPress = false;
    });
  }

  /// Whether [position] is further than the touch slop from the press.
  bool _hasLeftPress(Offset position) =>
      _pressOrigin != null && (position - _pressOrigin!).distance > kTouchSlop;

  void _handleDragUpdate(DragUpdateDetails details) {
    final double position = _dragPosition ?? (widget.value ? 1 : 0);
    final double delta = details.primaryDelta! / _thumbTravel;
    setState(() {
      _dragTravel += delta.abs();
      _leftPress = _leftPress || _hasLeftPress(details.globalPosition);
      _dragPosition = (position + delta).clamp(0.0, 1.0);
    });
  }

  void _handleDragEnd(DragEndDetails details) {
    final double? position = _dragPosition;
    if (position == null) return;
    setState(() => _dragPosition = null);
    // A press that barely moved, and stayed over the switch, is a click.
    // The mouse drag recognizer starts after about a pixel, while a touch
    // drag starts only after the touch slop, so a click with a little drift
    // still toggles. A press that slid off the switch changes nothing.
    final bool leftPress = _leftPress || _hasLeftPress(details.globalPosition);
    final bool value = (!leftPress && _dragTravel * _thumbTravel < kTouchSlop)
        ? !widget.value
        : (leftPress && _dragTravel * _thumbTravel < kTouchSlop)
            ? widget.value
            : position >= 0.5;
    if (value != widget.value) widget.onChanged!(value);
  }

  void _handleDragCancel() {
    if (_dragPosition != null) setState(() => _dragPosition = null);
  }

  @override
  void didUpdateWidget(TpSwitch oldWidget) {
    super.didUpdateWidget(oldWidget);
    // Disabling mid-drag detaches the drag callbacks, so the knob would
    // stay wherever it was left.
    if (widget.onChanged == null && _dragPosition != null) {
      _dragPosition = null;
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final bool enabled = widget.onChanged != null;
    final double adjust =
        (widget.density ?? TpDensity.platformDefault).adjustment;
    final bool reduceMotion =
        MediaQuery.maybeDisableAnimationsOf(context) ?? false;
    final Duration duration =
        theme.motion.scaled(theme.motion.base, disableAnimations: reduceMotion);
    final BorderRadius pill = BorderRadius.circular(TpSwitch.trackHeight / 2);

    // One node carries the label, the toggled state, and the tap action.
    return MergeSemantics(
      child: Semantics(
        toggled: widget.value,
        child: GestureDetector(
          excludeFromSemantics: true,
          dragStartBehavior: DragStartBehavior.down,
          supportedDevices: _dragDevices,
          onHorizontalDragStart: enabled ? _handleDragStart : null,
          onHorizontalDragUpdate: enabled ? _handleDragUpdate : null,
          onHorizontalDragEnd: enabled ? _handleDragEnd : null,
          onHorizontalDragCancel: enabled ? _handleDragCancel : null,
          child: TpPressable.builder(
            onPressed: enabled ? () => widget.onChanged!(!widget.value) : null,
            focusNode: widget.focusNode,
            isButton: false,
            semanticLabel: widget.semanticLabel,
            borderRadius: pill,
            showStateOverlay: false,
            builder:
                (BuildContext context, Set<WidgetState> states, Widget? _) {
              final bool hovered = states.contains(WidgetState.hovered);
              final bool on = widget.value && enabled;
              final Color track = on ? theme.colors.accent : theme.colors.track;
              final Color edge = on
                  ? const Color(0x2EFFFFFF)
                  : hovered
                      ? theme.colors.borderStrong
                      : theme.colors.borderHover;
              final double position = _dragPosition ?? (widget.value ? 1 : 0);
              Widget visual = AnimatedContainer(
                duration: duration,
                width: TpSwitch.trackWidth,
                height: TpSwitch.trackHeight,
                padding: const EdgeInsets.all(
                  (TpSwitch.trackHeight - TpSwitch.knobSize) / 2,
                ),
                decoration: BoxDecoration(
                  color: track,
                  borderRadius: pill,
                  border: Border.all(color: edge),
                  boxShadow: on && hovered
                      ? <BoxShadow>[
                          BoxShadow(
                              color: theme.colors.accentGlow, blurRadius: 10),
                        ]
                      : null,
                ),
                foregroundDecoration: BoxDecoration(
                  color: hovered ? theme.colors.hoverOverlay : null,
                  borderRadius: pill,
                ),
                child: AnimatedAlign(
                  duration: _dragPosition == null ? duration : Duration.zero,
                  curve: theme.motion.standard,
                  alignment: Alignment(-1 + 2 * position, 0),
                  child: Container(
                    width: TpSwitch.knobSize,
                    height: TpSwitch.knobSize,
                    decoration: BoxDecoration(
                      color: widget.value
                          ? const Color(0xFFFFFFFF)
                          : theme.colors.textMuted,
                      shape: BoxShape.circle,
                      boxShadow: const <BoxShadow>[
                        BoxShadow(
                          color: Color(0x59000000),
                          blurRadius: 3,
                          offset: Offset(0, 1),
                        ),
                      ],
                    ),
                  ),
                ),
              );
              if (!enabled) visual = Opacity(opacity: 0.4, child: visual);
              return SizedBox(
                width: 60,
                height: TpDensity.minTouchTarget + adjust,
                child: Center(child: visual),
              );
            },
          ),
        ),
      ),
    );
  }
}
