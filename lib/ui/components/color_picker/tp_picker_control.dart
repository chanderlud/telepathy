import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/foundation/tp_focus_ring.dart';

class TpPickerValues {
  const TpPickerValues(this.current, this.increased, this.decreased);

  final String current;
  final String increased;
  final String decreased;
}

class _NudgeIntent extends Intent {
  const _NudgeIntent(this.dx, this.dy);

  final double dx;
  final double dy;
}

/// A focusable, draggable picker surface drawn by [painter].
class PickerControl extends StatefulWidget {
  const PickerControl({
    super.key,
    required this.semanticLabel,
    required this.semanticValues,
    required this.onPosition,
    required this.onNudge,
    required this.painter,
    required this.radius,
  });

  final String semanticLabel;
  final TpPickerValues semanticValues;
  final void Function(Offset position, Size size) onPosition;
  final void Function(double dx, double dy) onNudge;
  final CustomPainter painter;
  final double radius;

  @override
  State<PickerControl> createState() => _PickerControlState();
}

class _PickerControlState extends State<PickerControl>
    with TpFocusHighlightMixin<PickerControl> {
  static const Map<ShortcutActivator, Intent> _shortcuts =
      <ShortcutActivator, Intent>{
    SingleActivator(LogicalKeyboardKey.arrowLeft): _NudgeIntent(-1, 0),
    SingleActivator(LogicalKeyboardKey.arrowRight): _NudgeIntent(1, 0),
    SingleActivator(LogicalKeyboardKey.arrowUp): _NudgeIntent(0, -1),
    SingleActivator(LogicalKeyboardKey.arrowDown): _NudgeIntent(0, 1),
    SingleActivator(LogicalKeyboardKey.arrowLeft, shift: true):
        _NudgeIntent(-10, 0),
    SingleActivator(LogicalKeyboardKey.arrowRight, shift: true):
        _NudgeIntent(10, 0),
    SingleActivator(LogicalKeyboardKey.arrowUp, shift: true):
        _NudgeIntent(0, -10),
    SingleActivator(LogicalKeyboardKey.arrowDown, shift: true):
        _NudgeIntent(0, 10),
  };

  late final Map<Type, Action<Intent>> _actions = <Type, Action<Intent>>{
    _NudgeIntent: CallbackAction<_NudgeIntent>(
      onInvoke: (_NudgeIntent intent) {
        widget.onNudge(intent.dx, intent.dy);
        return null;
      },
    ),
  };

  void _handle(Offset local) {
    final RenderBox box = context.findRenderObject()! as RenderBox;
    widget.onPosition(local, box.size);
  }

  @override
  Widget build(BuildContext context) {
    final BorderRadius radius = BorderRadius.circular(widget.radius);
    return Semantics(
      slider: true,
      label: widget.semanticLabel,
      value: widget.semanticValues.current,
      increasedValue: widget.semanticValues.increased,
      decreasedValue: widget.semanticValues.decreased,
      onIncrease: () => widget.onNudge(1, -1),
      onDecrease: () => widget.onNudge(-1, 1),
      child: FocusableActionDetector(
        shortcuts: _shortcuts,
        actions: _actions,
        mouseCursor: SystemMouseCursors.click,
        onFocusChange: setFocusHighlighted,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          // Semantics come from the slider annotation above; the pan
          // gesture's implicit scroll actions would only confuse it.
          excludeFromSemantics: true,
          onPanDown: (DragDownDetails d) => _handle(d.localPosition),
          onPanUpdate: (DragUpdateDetails d) => _handle(d.localPosition),
          child: TpFocusRing(
            visible: showFocusRing,
            borderRadius: radius,
            child: CustomPaint(painter: widget.painter, size: Size.infinite),
          ),
        ),
      ),
    );
  }
}
