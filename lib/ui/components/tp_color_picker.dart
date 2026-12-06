import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/foundation/tp_focus_ring.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// An HSV color picker: a saturation/brightness area, hue and alpha strips,
/// a preview swatch, and a hex field.
///
/// Colors set from outside (through [pickerColor]) or typed as hex are
/// emitted exactly; dragging emits the color for the dragged HSV value.
/// Every control is keyboard operable: arrow keys move by 1%, or by 10%
/// with Shift held.
class TpColorPicker extends StatefulWidget {
  const TpColorPicker({
    super.key,
    required this.pickerColor,
    required this.onColorChanged,
    this.enableAlpha = true,
    this.width = 300,
    this.areaHeight = 200,
  });

  final Color pickerColor;
  final ValueChanged<Color> onColorChanged;

  /// Shows the alpha strip and keeps alpha in emitted colors. When false,
  /// emitted colors are always opaque.
  final bool enableAlpha;
  final double width;
  final double areaHeight;

  /// Formats [color] the way the hex field displays it: '#AARRGGBB', or
  /// '#RRGGBB' when [withAlpha] is false.
  static String formatHex(Color color, {bool withAlpha = true}) {
    final String argb =
        color.toARGB32().toRadixString(16).padLeft(8, '0').toUpperCase();
    return '#${withAlpha ? argb : argb.substring(2)}';
  }

  /// Parses '#RGB', '#RRGGBB', or '#AARRGGBB' (the '#' is optional, case
  /// does not matter, surrounding whitespace is ignored). Returns null for
  /// anything else. Colors without an alpha component are opaque.
  static Color? parseHex(String input) {
    String value = input.trim();
    if (value.startsWith('#')) value = value.substring(1);
    if (!RegExp(r'^[0-9a-fA-F]+$').hasMatch(value)) return null;
    switch (value.length) {
      case 3:
        value = value.split('').map((String c) => '$c$c').join();
        return Color(int.parse('FF$value', radix: 16));
      case 6:
        return Color(int.parse('FF$value', radix: 16));
      case 8:
        return Color(int.parse(value, radix: 16));
      default:
        return null;
    }
  }

  @override
  State<TpColorPicker> createState() => _TpColorPickerState();
}

class _TpColorPickerState extends State<TpColorPicker> {
  late HSVColor _hsv;
  late Color _color;
  final TextEditingController _hexController = TextEditingController();
  final FocusNode _hexFocus = FocusNode(debugLabel: 'TpColorPicker hex');
  bool _hexInvalid = false;

  @override
  void initState() {
    super.initState();
    _adopt(_normalize(widget.pickerColor));
    _hexFocus.addListener(_onHexFocusChanged);
  }

  @override
  void didUpdateWidget(TpColorPicker oldWidget) {
    super.didUpdateWidget(oldWidget);
    final Color incoming = _normalize(widget.pickerColor);
    if (incoming != _color) {
      _adopt(incoming);
    }
  }

  @override
  void dispose() {
    _hexController.dispose();
    _hexFocus.dispose();
    super.dispose();
  }

  Color _normalize(Color color) =>
      widget.enableAlpha ? color : color.withAlpha(255);

  void _adopt(Color color) {
    _color = color;
    _hsv = HSVColor.fromColor(color);
    if (!_hexFocus.hasFocus) _syncHexText();
  }

  void _syncHexText() {
    final String text =
        TpColorPicker.formatHex(_color, withAlpha: widget.enableAlpha);
    _hexController.value = TextEditingValue(
      text: text,
      selection: TextSelection.collapsed(offset: text.length),
    );
    _hexInvalid = false;
  }

  void _onHexFocusChanged() {
    if (!_hexFocus.hasFocus) setState(_syncHexText);
  }

  void _emit(Color color) {
    _color = color;
    if (!_hexFocus.hasFocus) _syncHexText();
    widget.onColorChanged(color);
  }

  void _setHsv(HSVColor hsv) {
    final HSVColor next = widget.enableAlpha ? hsv : hsv.withAlpha(1);
    setState(() => _hsv = next);
    _emit(next.toColor());
  }

  void _onHexChanged(String text) {
    final Color? parsed = TpColorPicker.parseHex(text);
    setState(() => _hexInvalid = parsed == null);
    if (parsed == null) return;
    final Color color = _normalize(parsed);
    setState(() => _hsv = HSVColor.fromColor(color));
    _emit(color);
  }

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final double gap = theme.space.xl;

    return SizedBox(
      width: widget.width,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          SizedBox(
            height: widget.areaHeight,
            child: _PickerControl(
              semanticLabel: 'Saturation and brightness',
              semanticValues: _areaValues(),
              onPosition: (Offset p, Size s) => _setHsv(_hsv
                  .withSaturation((p.dx / s.width).clamp(0.0, 1.0))
                  .withValue(1 - (p.dy / s.height).clamp(0.0, 1.0))),
              onNudge: (double dx, double dy) => _setHsv(_hsv
                  .withSaturation((_hsv.saturation + dx / 100).clamp(0.0, 1.0))
                  .withValue((_hsv.value - dy / 100).clamp(0.0, 1.0))),
              painter: _AreaPainter(
                hsv: _hsv,
                radius: theme.radii.lg,
                outline: theme.colors.borderSubtle,
              ),
              radius: theme.radii.lg,
            ),
          ),
          SizedBox(height: gap),
          Row(
            children: <Widget>[
              _Swatch(color: _color, size: widget.enableAlpha ? 40 : 28),
              SizedBox(width: gap),
              Expanded(
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: <Widget>[
                    _strip(
                      label: 'Hue',
                      values: _hueValues(),
                      onPosition: (Offset p, Size s) => _setHsv(
                          _hsv.withHue(_stripFraction(p.dx, s.width) * 360)),
                      onNudge: (double dx, double dy) => _setHsv(_hsv
                          .withHue((_hsv.hue + dx * 3.6).clamp(0.0, 360.0))),
                      painter: _HueStripPainter(hue: _hsv.hue),
                    ),
                    if (widget.enableAlpha) ...<Widget>[
                      SizedBox(height: theme.space.lg),
                      _strip(
                        label: 'Opacity',
                        values: _alphaValues(),
                        onPosition: (Offset p, Size s) => _setHsv(
                            _hsv.withAlpha(_stripFraction(p.dx, s.width))),
                        onNudge: (double dx, double dy) => _setHsv(
                            _hsv.withAlpha(
                                (_hsv.alpha + dx / 100).clamp(0.0, 1.0))),
                        painter: _AlphaStripPainter(color: _hsv.toColor()),
                      ),
                    ],
                  ],
                ),
              ),
            ],
          ),
          SizedBox(height: gap),
          Row(
            children: <Widget>[
              Text(
                'Hex',
                style:
                    theme.type.caption.copyWith(color: theme.colors.textMuted),
              ),
              SizedBox(width: theme.space.base),
              Expanded(child: _hexField(context)),
              if (widget.enableAlpha) ...<Widget>[
                SizedBox(width: theme.space.base),
                SizedBox(
                  width: 44,
                  child: Text(
                    '${(_color.a * 100).round()}%',
                    textAlign: TextAlign.end,
                    style: theme.type.caption
                        .copyWith(color: theme.colors.textMuted),
                  ),
                ),
              ],
            ],
          ),
        ],
      ),
    );
  }

  _SemanticValues _areaValues() {
    String describe(double s, double v) =>
        'saturation ${(s * 100).round()}%, brightness ${(v * 100).round()}%';
    final double s = _hsv.saturation;
    final double v = _hsv.value;
    return _SemanticValues(
      describe(s, v),
      describe((s + 0.01).clamp(0.0, 1.0), (v + 0.01).clamp(0.0, 1.0)),
      describe((s - 0.01).clamp(0.0, 1.0), (v - 0.01).clamp(0.0, 1.0)),
    );
  }

  _SemanticValues _hueValues() {
    String describe(double h) => '${h.round()} degrees';
    return _SemanticValues(
      describe(_hsv.hue),
      describe((_hsv.hue + 3.6).clamp(0.0, 360.0)),
      describe((_hsv.hue - 3.6).clamp(0.0, 360.0)),
    );
  }

  _SemanticValues _alphaValues() {
    String describe(double a) => '${(a * 100).round()}%';
    return _SemanticValues(
      describe(_hsv.alpha),
      describe((_hsv.alpha + 0.01).clamp(0.0, 1.0)),
      describe((_hsv.alpha - 0.01).clamp(0.0, 1.0)),
    );
  }

  Widget _strip({
    required String label,
    required _SemanticValues values,
    required void Function(Offset, Size) onPosition,
    required void Function(double, double) onNudge,
    required CustomPainter painter,
  }) {
    return SizedBox(
      height: 18,
      child: _PickerControl(
        semanticLabel: label,
        semanticValues: values,
        onPosition: onPosition,
        onNudge: onNudge,
        painter: painter,
        radius: 9,
      ),
    );
  }

  Widget _hexField(BuildContext context) {
    final theme = context.tp;
    return Semantics(
      label: 'Hex color',
      child: DecoratedBox(
        decoration: BoxDecoration(
          color: theme.colors.bgRaised,
          borderRadius: BorderRadius.circular(theme.radii.lg),
          border: Border.all(
            color: _hexInvalid
                ? theme.colors.dangerText
                : theme.colors.borderSubtle,
          ),
        ),
        child: Padding(
          padding: EdgeInsets.symmetric(
            horizontal: theme.space.base,
            vertical: theme.space.sm,
          ),
          child: EditableText(
            controller: _hexController,
            focusNode: _hexFocus,
            style: theme.type.base,
            cursorColor: theme.colors.accent,
            backgroundCursorColor: theme.colors.textDisabled,
            selectionColor: theme.colors.selection,
            keyboardType: TextInputType.visiblePassword,
            autocorrect: false,
            enableSuggestions: false,
            inputFormatters: <TextInputFormatter>[
              // Invalid characters are kept and flagged rather than
              // silently dropped, which could turn a typo into a different
              // valid color.
              LengthLimitingTextInputFormatter(9),
            ],
            onChanged: _onHexChanged,
            onSubmitted: (_) => setState(_syncHexText),
          ),
        ),
      ),
    );
  }
}

/// Current, increased, and decreased values announced for a picker control.
class _SemanticValues {
  const _SemanticValues(this.current, this.increased, this.decreased);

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
class _PickerControl extends StatefulWidget {
  const _PickerControl({
    required this.semanticLabel,
    required this.semanticValues,
    required this.onPosition,
    required this.onNudge,
    required this.painter,
    required this.radius,
  });

  final String semanticLabel;
  final _SemanticValues semanticValues;
  final void Function(Offset position, Size size) onPosition;
  final void Function(double dx, double dy) onNudge;
  final CustomPainter painter;
  final double radius;

  @override
  State<_PickerControl> createState() => _PickerControlState();
}

class _PickerControlState extends State<_PickerControl> {
  bool _focused = false;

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
        onFocusChange: (bool value) => setState(() => _focused = value),
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          // Semantics come from the slider annotation above; the pan
          // gesture's implicit scroll actions would only confuse it.
          excludeFromSemantics: true,
          onPanDown: (DragDownDetails d) => _handle(d.localPosition),
          onPanUpdate: (DragUpdateDetails d) => _handle(d.localPosition),
          child: TpFocusRing(
            visible: _focusHighlight,
            borderRadius: radius,
            child: CustomPaint(painter: widget.painter, size: Size.infinite),
          ),
        ),
      ),
    );
  }
}

void _paintThumb(Canvas canvas, Offset center, Color fill) {
  canvas.drawCircle(center, 9, Paint()..color = const Color(0x66000000));
  canvas.drawCircle(center, 8, Paint()..color = const Color(0xFFFFFFFF));
  canvas.drawCircle(center, 6, Paint()..color = fill);
}

class _AreaPainter extends CustomPainter {
  _AreaPainter(
      {required this.hsv, required this.radius, required this.outline});

  final HSVColor hsv;
  final double radius;
  final Color outline;

  @override
  void paint(Canvas canvas, Size size) {
    final Rect rect = Offset.zero & size;
    final RRect rrect = RRect.fromRectAndRadius(rect, Radius.circular(radius));
    canvas.save();
    canvas.clipRRect(rrect);
    canvas.drawRect(
        rect, Paint()..color = HSVColor.fromAHSV(1, hsv.hue, 1, 1).toColor());
    canvas.drawRect(
      rect,
      Paint()
        ..shader = const LinearGradient(
          colors: <Color>[Color(0xFFFFFFFF), Color(0x00FFFFFF)],
        ).createShader(rect),
    );
    canvas.drawRect(
      rect,
      Paint()
        ..shader = const LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: <Color>[Color(0x00000000), Color(0xFF000000)],
        ).createShader(rect),
    );
    canvas.restore();
    canvas.drawRRect(
      rrect,
      Paint()
        ..style = PaintingStyle.stroke
        ..color = outline,
    );
    _paintThumb(
      canvas,
      Offset(hsv.saturation * size.width, (1 - hsv.value) * size.height),
      hsv.withAlpha(1).toColor(),
    );
  }

  @override
  bool shouldRepaint(_AreaPainter old) =>
      old.hsv != hsv || old.radius != radius || old.outline != outline;
}

/// Horizontal inset that keeps strip thumbs inside the strip at 0 and 100%.
const double _stripInset = 9;

double _stripX(double fraction, double width) =>
    _stripInset + fraction * (width - 2 * _stripInset);

double _stripFraction(double x, double width) =>
    ((x - _stripInset) / (width - 2 * _stripInset)).clamp(0.0, 1.0);

class _HueStripPainter extends CustomPainter {
  _HueStripPainter({required this.hue});

  final double hue;

  @override
  void paint(Canvas canvas, Size size) {
    final Rect rect = Offset(0, size.height / 2 - 5) & Size(size.width, 10);
    canvas.drawRRect(
      RRect.fromRectAndRadius(rect, const Radius.circular(5)),
      Paint()
        ..shader = LinearGradient(
          colors: <Color>[
            for (int h = 0; h <= 360; h += 60)
              HSVColor.fromAHSV(1, h.toDouble(), 1, 1).toColor(),
          ],
        ).createShader(rect),
    );
    _paintThumb(
      canvas,
      Offset(_stripX(hue / 360, size.width), size.height / 2),
      HSVColor.fromAHSV(1, hue, 1, 1).toColor(),
    );
  }

  @override
  bool shouldRepaint(_HueStripPainter old) => old.hue != hue;
}

void _paintCheckerboard(Canvas canvas, Rect rect) {
  const double cell = 5;
  canvas.drawRect(rect, Paint()..color = const Color(0xFFBDBDBD));
  final Paint dark = Paint()..color = const Color(0xFF757575);
  for (double y = rect.top; y < rect.bottom; y += cell) {
    for (double x = rect.left; x < rect.right; x += cell) {
      final int col = ((x - rect.left) / cell).floor();
      final int row = ((y - rect.top) / cell).floor();
      if ((col + row).isOdd) {
        canvas.drawRect(
          Rect.fromLTRB(x, y, (x + cell).clamp(x, rect.right),
              (y + cell).clamp(y, rect.bottom)),
          dark,
        );
      }
    }
  }
}

class _AlphaStripPainter extends CustomPainter {
  _AlphaStripPainter({required this.color});

  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final Rect rect = Offset(0, size.height / 2 - 5) & Size(size.width, 10);
    final RRect rrect = RRect.fromRectAndRadius(rect, const Radius.circular(5));
    canvas.save();
    canvas.clipRRect(rrect);
    _paintCheckerboard(canvas, rect);
    canvas.drawRect(
      rect,
      Paint()
        ..shader = LinearGradient(
          colors: <Color>[color.withAlpha(0), color.withAlpha(255)],
        ).createShader(rect),
    );
    canvas.restore();
    _paintThumb(
      canvas,
      Offset(_stripX(color.a, size.width), size.height / 2),
      color,
    );
  }

  @override
  bool shouldRepaint(_AlphaStripPainter old) => old.color != color;
}

class _Swatch extends StatelessWidget {
  const _Swatch({required this.color, required this.size});

  final Color color;
  final double size;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    return ExcludeSemantics(
      child: SizedBox.square(
        dimension: size,
        child: CustomPaint(
          painter: _SwatchPainter(
            color: color,
            radius: theme.radii.lg,
            outline: theme.colors.borderSubtle,
          ),
        ),
      ),
    );
  }
}

class _SwatchPainter extends CustomPainter {
  _SwatchPainter(
      {required this.color, required this.radius, required this.outline});

  final Color color;
  final double radius;
  final Color outline;

  @override
  void paint(Canvas canvas, Size size) {
    final Rect rect = Offset.zero & size;
    final RRect rrect = RRect.fromRectAndRadius(rect, Radius.circular(radius));
    canvas.save();
    canvas.clipRRect(rrect);
    _paintCheckerboard(canvas, rect);
    canvas.drawRect(rect, Paint()..color = color);
    canvas.restore();
    canvas.drawRRect(
      rrect,
      Paint()
        ..style = PaintingStyle.stroke
        ..color = outline,
    );
  }

  @override
  bool shouldRepaint(_SwatchPainter old) =>
      old.color != color || old.radius != radius || old.outline != outline;
}
