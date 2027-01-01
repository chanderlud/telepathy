import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter/scheduler.dart';
import 'package:telepathy/ui/foundation/tp_focus_ring.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// A horizontal slider whose thumb center reaches both edges of its box. Arrow
/// keys move by one division, or by 5% without [divisions].
class TpSlider extends StatefulWidget {
  const TpSlider({
    super.key,
    required this.value,
    required this.onChanged,
    this.min = 0,
    this.max = 1,
    this.divisions,
    this.label,
    this.semanticLabel,
    this.formatValue,
    this.adjustsVertically = true,
    this.onChangeStart,
    this.onChangeEnd,
    this.focusNode,
    this.height = TpSlider.defaultHeight,
  })  : assert(min < max),
        assert(divisions == null || divisions > 0),
        assert(height >= thumbSize + 4);

  final double value;

  /// Null disables the slider.
  final ValueChanged<double>? onChanged;
  final double min;
  final double max;
  final int? divisions;

  /// Shown in the value bubble while dragging, and announced as the value.
  final String? label;

  /// Accessible name of the slider.
  final String? semanticLabel;

  /// Writes a value the way it is announced. Without it, [label] is announced
  /// for the current value and a percentage for those next to it.
  final String Function(double value)? formatValue;

  /// Whether the up and down arrow keys adjust the slider too.
  final bool adjustsVertically;
  final ValueChanged<double>? onChangeStart;
  final ValueChanged<double>? onChangeEnd;
  final FocusNode? focusNode;

  /// Height of the layout box and the vertical hit area. The track and thumb
  /// keep their size.
  final double height;

  static const double defaultHeight = 48;
  static const double trackHeight = 4;
  static const double thumbSize = 18;

  @override
  State<TpSlider> createState() => _TpSliderState();
}

class _AdjustIntent extends Intent {
  const _AdjustIntent(this.steps);
  final double steps;
}

class _JumpIntent extends Intent {
  const _JumpIntent({required this.toMax});
  final bool toMax;
}

class _TpSliderState extends State<TpSlider>
    with TpFocusHighlightMixin<TpSlider> {
  bool _dragging = false;
  bool _hovered = false;

  bool get _enabled => widget.onChanged != null;

  double get _fraction =>
      ((widget.value - widget.min) / (widget.max - widget.min)).clamp(0.0, 1.0);

  double _snap(double fraction) {
    final double clamped = fraction.clamp(0.0, 1.0);
    final int? divisions = widget.divisions;
    if (divisions == null) return clamped;
    return (clamped * divisions).round() / divisions;
  }

  double _valueFor(double fraction) =>
      widget.min + _snap(fraction) * (widget.max - widget.min);

  double get _step => widget.divisions == null ? 0.05 : 1 / widget.divisions!;

  void _emit(double fraction) {
    final double next = _valueFor(fraction);
    if (next != widget.value) widget.onChanged?.call(next);
  }

  double _fractionAt(Offset local) {
    final RenderBox box = context.findRenderObject()! as RenderBox;
    return box.size.width == 0 ? 0 : local.dx / box.size.width;
  }

  void _finishDrag() {
    if (!_dragging) return;
    setState(() => _dragging = false);
    widget.onChangeEnd?.call(widget.value);
  }

  @override
  void didUpdateWidget(TpSlider oldWidget) {
    super.didUpdateWidget(oldWidget);
    // Disabling mid-drag detaches the drag callbacks, so the interaction
    // would never end and the value bubble would stay up.
    if (!_enabled && _dragging) {
      _dragging = false;
      // The tree is being rebuilt; a callback that rebuilds its own page
      // must not run now.
      final ValueChanged<double>? onChangeEnd = widget.onChangeEnd;
      final double value = widget.value;
      SchedulerBinding.instance.addPostFrameCallback((Duration _) {
        onChangeEnd?.call(value);
      });
    }
  }

  void _keyboardAdjust(double fractionDelta) {
    if (!_enabled) return;
    final double start = widget.value;
    widget.onChangeStart?.call(start);
    final double next = _valueFor(_fraction + fractionDelta);
    if (next != start) widget.onChanged!(next);
    widget.onChangeEnd?.call(next);
  }

  late final Map<Type, Action<Intent>> _actions = <Type, Action<Intent>>{
    _AdjustIntent: CallbackAction<_AdjustIntent>(
      onInvoke: (_AdjustIntent intent) {
        _keyboardAdjust(intent.steps * _step);
        return null;
      },
    ),
    _JumpIntent: CallbackAction<_JumpIntent>(
      onInvoke: (_JumpIntent intent) {
        _keyboardAdjust(intent.toMax ? 1 - _fraction : -_fraction);
        return null;
      },
    ),
  };

  Map<ShortcutActivator, Intent> get _shortcuts {
    final double page =
        widget.divisions == null ? 4 : (0.2 * widget.divisions!).ceilToDouble();
    return <ShortcutActivator, Intent>{
      const SingleActivator(LogicalKeyboardKey.arrowRight):
          const _AdjustIntent(1),
      if (widget.adjustsVertically) ...<ShortcutActivator, Intent>{
        const SingleActivator(LogicalKeyboardKey.arrowUp):
            const _AdjustIntent(1),
        const SingleActivator(LogicalKeyboardKey.arrowDown):
            const _AdjustIntent(-1),
      },
      const SingleActivator(LogicalKeyboardKey.arrowLeft):
          const _AdjustIntent(-1),
      const SingleActivator(LogicalKeyboardKey.pageUp): _AdjustIntent(page),
      const SingleActivator(LogicalKeyboardKey.pageDown): _AdjustIntent(-page),
      const SingleActivator(LogicalKeyboardKey.home):
          const _JumpIntent(toMax: false),
      const SingleActivator(LogicalKeyboardKey.end):
          const _JumpIntent(toMax: true),
    };
  }

  String _describe(double fraction) {
    final double v = _valueFor(fraction);
    final String Function(double)? formatValue = widget.formatValue;
    if (formatValue != null) return formatValue(v);
    if (widget.label != null && v == widget.value) return widget.label!;
    return '${(_snap(fraction) * 100).round()}%';
  }

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final double fraction = _fraction;
    final bool active = _enabled && (_dragging || _hovered);

    Widget slider = CustomPaint(
      size: Size(double.infinity, widget.height),
      painter: _SliderPainter(
        fraction: fraction,
        activeColor: theme.colors.accent,
        inactiveColor: theme.colors.track,
        thumbColor: theme.colors.accent,
        ringColor: theme.colors.textPrimary,
        haloColor: active ? theme.colors.accentSoft : null,
        thumbSize: active ? TpSlider.thumbSize + 2 : TpSlider.thumbSize,
        focusColor: showFocusRing ? theme.colors.focusRing : null,
        focusGap: theme.focus.gap,
        focusWidth: theme.focus.width,
      ),
    );

    if (_dragging && widget.label != null) {
      slider = Stack(
        clipBehavior: Clip.none,
        children: <Widget>[
          slider,
          Positioned.fill(
            child: CustomSingleChildLayout(
              delegate: _BubbleLayout(fraction: fraction),
              child: _ValueBubble(text: widget.label!),
            ),
          ),
        ],
      );
    }

    slider = GestureDetector(
      behavior: HitTestBehavior.opaque,
      excludeFromSemantics: true,
      onHorizontalDragStart: _enabled
          ? (DragStartDetails d) {
              setState(() => _dragging = true);
              widget.onChangeStart?.call(widget.value);
              _emit(_fractionAt(d.localPosition));
            }
          : null,
      onHorizontalDragUpdate: _enabled
          ? (DragUpdateDetails d) => _emit(_fractionAt(d.localPosition))
          : null,
      onHorizontalDragEnd:
          _enabled ? (DragEndDetails d) => _finishDrag() : null,
      onHorizontalDragCancel: _enabled ? _finishDrag : null,
      onTapUp: _enabled
          ? (TapUpDetails d) {
              final double start = widget.value;
              final double next = _valueFor(_fractionAt(d.localPosition));
              widget.onChangeStart?.call(start);
              if (next != start) widget.onChanged!(next);
              widget.onChangeEnd?.call(next);
            }
          : null,
      child: slider,
    );

    if (!_enabled) slider = Opacity(opacity: 0.4, child: slider);

    return Semantics(
      slider: true,
      label: widget.semanticLabel,
      enabled: _enabled,
      value: widget.formatValue?.call(widget.value) ?? _describe(fraction),
      increasedValue: _describe(fraction + _step),
      decreasedValue: _describe(fraction - _step),
      onIncrease: _enabled ? () => _keyboardAdjust(_step) : null,
      onDecrease: _enabled ? () => _keyboardAdjust(-_step) : null,
      child: FocusableActionDetector(
        enabled: _enabled,
        focusNode: widget.focusNode,
        shortcuts: _shortcuts,
        actions: _actions,
        mouseCursor:
            _enabled ? SystemMouseCursors.click : SystemMouseCursors.basic,
        onFocusChange: setFocusHighlighted,
        child: MouseRegion(
          onEnter: (_) => setState(() => _hovered = true),
          onExit: (_) => setState(() => _hovered = false),
          child: SizedBox(
            height: widget.height,
            width: double.infinity,
            child: slider,
          ),
        ),
      ),
    );
  }
}

class _SliderPainter extends CustomPainter {
  _SliderPainter({
    required this.fraction,
    required this.activeColor,
    required this.inactiveColor,
    required this.thumbColor,
    required this.ringColor,
    required this.haloColor,
    required this.thumbSize,
    required this.focusColor,
    required this.focusGap,
    required this.focusWidth,
  });

  final double fraction;
  final Color activeColor;
  final Color inactiveColor;
  final Color thumbColor;

  /// The light ring that separates the thumb from the filled track.
  final Color ringColor;

  /// A soft disc behind the thumb while hovered or dragged.
  final Color? haloColor;
  final double thumbSize;
  final Color? focusColor;
  final double focusGap;
  final double focusWidth;

  @override
  void paint(Canvas canvas, Size size) {
    final double cy = size.height / 2;
    final double x = fraction * size.width;
    const double h = TpSlider.trackHeight;
    const Radius r = Radius.circular(h / 2);
    canvas.drawRRect(
      RRect.fromLTRBR(0, cy - h / 2, size.width, cy + h / 2, r),
      Paint()..color = inactiveColor,
    );
    if (x > 0) {
      canvas.drawRRect(
        RRect.fromLTRBR(0, cy - h / 2, x, cy + h / 2, r),
        Paint()..color = activeColor,
      );
    }
    final Offset center = Offset(x, cy);
    if (haloColor != null) {
      canvas.drawCircle(center, thumbSize / 2 + 7, Paint()..color = haloColor!);
    }
    canvas.drawCircle(center, thumbSize / 2, Paint()..color = thumbColor);
    canvas.drawCircle(
      center,
      thumbSize / 2 - 1,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2
        ..color = ringColor,
    );
    if (focusColor != null) {
      canvas.drawCircle(
        center,
        thumbSize / 2 + focusGap + focusWidth / 2,
        Paint()
          ..style = PaintingStyle.stroke
          ..strokeWidth = focusWidth
          ..color = focusColor!,
      );
    }
  }

  @override
  bool shouldRepaint(_SliderPainter old) =>
      old.fraction != fraction ||
      old.activeColor != activeColor ||
      old.inactiveColor != inactiveColor ||
      old.thumbColor != thumbColor ||
      old.ringColor != ringColor ||
      old.haloColor != haloColor ||
      old.thumbSize != thumbSize ||
      old.focusColor != focusColor;
}

class _BubbleLayout extends SingleChildLayoutDelegate {
  _BubbleLayout({required this.fraction});

  final double fraction;

  @override
  BoxConstraints getConstraintsForChild(BoxConstraints constraints) =>
      constraints.loosen();

  @override
  Offset getPositionForChild(Size size, Size childSize) {
    final double x = fraction * size.width - childSize.width / 2;
    return Offset(
        x, size.height / 2 - TpSlider.thumbSize / 2 - 6 - childSize.height);
  }

  @override
  bool shouldRelayout(_BubbleLayout old) => old.fraction != fraction;
}

class _ValueBubble extends StatelessWidget {
  const _ValueBubble({required this.text});

  final String text;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    // A solid accent chip, so it reads cleanly over the row label it can
    // overlap while dragging.
    return DecoratedBox(
      decoration: BoxDecoration(
        color: theme.colors.accent,
        borderRadius: BorderRadius.circular(theme.radii.sm),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
        child: Text(
          text,
          style: theme.type.base
              .merge(theme.type.small)
              .copyWith(color: theme.colors.onAccent),
        ),
      ),
    );
  }
}
