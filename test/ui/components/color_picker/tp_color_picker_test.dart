import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/components/color_picker/tp_color_picker.dart';
import 'package:telepathy/ui/theme/tp_colors.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

import '../../support.dart';

class _Harness extends StatefulWidget {
  const _Harness({required this.initial, this.enableAlpha = true});

  final Color initial;
  final bool enableAlpha;

  @override
  State<_Harness> createState() => _HarnessState();
}

class _HarnessState extends State<_Harness> {
  late Color color = widget.initial;
  final List<Color> emitted = <Color>[];

  void setExternal(Color value) => setState(() => color = value);

  @override
  Widget build(BuildContext context) {
    return Center(
      child: TpColorPicker(
        pickerColor: color,
        enableAlpha: widget.enableAlpha,
        onColorChanged: (Color value) {
          emitted.add(value);
          setState(() => color = value);
        },
      ),
    );
  }
}

Future<_HarnessState> _pump(WidgetTester tester, Color initial,
    {bool enableAlpha = true}) async {
  await tester.binding.setSurfaceSize(const Size(600, 600));
  addTearDown(() => tester.binding.setSurfaceSize(null));
  await tester.pumpWidget(
      tpTestApp(home: _Harness(initial: initial, enableAlpha: enableAlpha)));
  return tester.state<_HarnessState>(find.byType(_Harness));
}

String _hexText(WidgetTester tester) =>
    tester.widget<EditableText>(find.byType(EditableText)).controller.text;

Finder _semantics(String label) => find.bySemanticsLabel(label);

void main() {
  group('parseHex', () {
    test('accepts #RGB, #RRGGBB, and #AARRGGBB in any case', () {
      expect(TpColorPicker.parseHex('#5538e5'), const Color(0xFF5538E5));
      expect(TpColorPicker.parseHex('5538E5'), const Color(0xFF5538E5));
      expect(TpColorPicker.parseHex('#805538E5'), const Color(0x805538E5));
      expect(TpColorPicker.parseHex('#fa0'), const Color(0xFFFFAA00));
      expect(TpColorPicker.parseHex('  #00000000 '), const Color(0x00000000));
    });

    test('rejects malformed input', () {
      for (final String bad in <String>[
        '',
        '#',
        '#12345',
        '#1234567',
        '#123456789',
        'zzzzzz',
        '#ＦＦ0000', // full-width digits
        '##5538e5',
        '#55 38e5',
      ]) {
        expect(TpColorPicker.parseHex(bad), isNull, reason: bad);
      }
    });

    test('formats with or without alpha', () {
      expect(TpColorPicker.formatHex(const Color(0x805538E5)), '#805538E5');
      expect(TpColorPicker.formatHex(const Color(0x805538E5), withAlpha: false),
          '#5538E5');
      expect(TpColorPicker.formatHex(const Color(0x00000000)), '#00000000');
    });
  });

  testWidgets('round-trips exact ARGB values through hex entry',
      (WidgetTester tester) async {
    final _HarnessState state = await _pump(tester, const Color(0xFF5538E5));
    expect(_hexText(tester), '#FF5538E5');

    for (final Color color in const <Color>[
      Color(0x00000000),
      Color(0xFFFFFFFF),
      Color(0xFFFF0000),
      Color(0xFF00FF00),
      Color(0xFF0000FF),
      Color(0x80FFFF00),
      Color(0x8000FFFF),
      Color(0xFF010203),
      Color(0x7F5538E5),
      Color(0xFF808080),
      Color(0x01FEFDFC),
    ]) {
      final String hex = TpColorPicker.formatHex(color);
      await tester.enterText(find.byType(EditableText), hex);
      await tester.pump();
      expect(state.emitted.last, color, reason: hex);
    }
  });

  testWidgets(
      'round-trips every 8-bit gray and a spread of colors through '
      'an external update', (WidgetTester tester) async {
    final _HarnessState state = await _pump(tester, const Color(0xFF000000));
    final List<Color> colors = <Color>[
      for (int v = 0; v < 256; v += 5) Color.fromARGB(255, v, v, v),
      for (int i = 0; i < 64; i++)
        Color.fromARGB(
            (i * 37) % 256, (i * 53) % 256, (i * 101) % 256, (i * 197) % 256),
    ];
    for (final Color color in colors) {
      state.setExternal(color);
      await tester.pump();
      expect(_hexText(tester), TpColorPicker.formatHex(color));
    }
    expect(state.emitted, isEmpty,
        reason: 'external updates must not echo back as changes');
  });

  testWidgets(
      'keeps the chosen color when its parent rebuilds with the old one',
      (WidgetTester tester) async {
    final List<Color> chosen = <Color>[];
    Widget dialog(double width) => tpTestApp(
          home: Center(
            child: TpColorPicker(
              pickerColor: const Color(0xFF5538E5),
              width: width,
              onColorChanged: chosen.add,
            ),
          ),
        );
    await tester.pumpWidget(dialog(300));
    await tester.enterText(find.byType(EditableText), '#FFE53935');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();

    await tester.pumpWidget(dialog(280));

    expect(_hexText(tester), '#FFE53935');
    expect(chosen, <Color>[const Color(0xFFE53935)]);
  });

  testWidgets('invalid hex marks the field and does not emit, blur reverts',
      (WidgetTester tester) async {
    final _HarnessState state = await _pump(tester, const Color(0xFF5538E5));
    await tester.enterText(find.byType(EditableText), '#12');
    await tester.pump();
    expect(state.emitted, isEmpty);
    final DecoratedBox box = tester.widget<DecoratedBox>(find
        .ancestor(
            of: find.byType(EditableText), matching: find.byType(DecoratedBox))
        .first);
    expect((box.decoration as BoxDecoration).border,
        Border.all(color: TpThemeData.dark().colors.dangerText));

    // Non-hex characters, including emoji and full-width letters, are kept
    // and flagged instead of being dropped into a different valid color.
    await tester.enterText(find.byType(EditableText), '#80zz38E5');
    await tester.pump();
    expect(_hexText(tester), '#80zz38E5');
    expect(state.emitted, isEmpty);
    await tester.enterText(find.byType(EditableText), '#ab😀ｃ');
    await tester.pump();
    expect(state.emitted, isEmpty);

    FocusManager.instance.primaryFocus?.unfocus();
    await tester.pump();
    expect(_hexText(tester), '#FF5538E5');
    expect(state.emitted, isEmpty);
  });

  testWidgets('dragging the area sets saturation and brightness',
      (WidgetTester tester) async {
    final _HarnessState state = await _pump(tester, const Color(0xFF808080));
    final Finder area = _semantics('Saturation and brightness');
    final Rect rect = tester.getRect(area);

    // Hue of a gray is 0 (red); top-right is full saturation and value.
    await tester.tapAt(rect.topRight + const Offset(-0.01, 0.01));
    await tester.pump();
    final HSVColor hsv = HSVColor.fromColor(state.emitted.last);
    expect(hsv.saturation, closeTo(1, 0.01));
    expect(hsv.value, closeTo(1, 0.01));
    expect(state.emitted.last.r, closeTo(1, 0.01));

    await tester.tapAt(rect.bottomLeft + const Offset(0.01, -0.01));
    await tester.pump();
    expect(state.emitted.last.toARGB32() & 0x00FFFFFF, lessThan(0x00030303));

    // Dragging past the edges clamps.
    await tester.dragFrom(rect.center, const Offset(-1000, -1000));
    await tester.pump();
    final HSVColor clamped = HSVColor.fromColor(state.emitted.last);
    expect(clamped.saturation, 0);
    expect(clamped.value, 1);
  });

  testWidgets('a press a quarter in from the left gives a quarter of the color',
      (WidgetTester tester) async {
    final _HarnessState state = await _pump(tester, const Color(0xFF808080));
    final Rect area = tester.getRect(_semantics('Saturation and brightness'));

    await tester.tapAt(area.topLeft + Offset(area.width / 4, 1));
    await tester.pump();

    expect(
        HSVColor.fromColor(state.emitted.last).saturation, closeTo(0.25, 0.01));
  });

  testWidgets('a typed color moves every control to it',
      (WidgetTester tester) async {
    await _pump(tester, const Color(0xFF808080));

    await tester.enterText(find.byType(EditableText), '#8000FF00');
    await tester.pump();

    expect(tester.getSemantics(_semantics('Saturation and brightness')).value,
        'saturation 100%, brightness 100%');
    expect(tester.getSemantics(_semantics('Hue')).value, '120 degrees');
    expect(tester.getSemantics(_semantics('Opacity')).value, '50%');
  });

  testWidgets('an incomplete color is flagged only until it is complete',
      (WidgetTester tester) async {
    Border border() => (tester
            .widget<DecoratedBox>(find
                .ancestor(
                    of: find.byType(EditableText),
                    matching: find.byType(DecoratedBox))
                .first)
            .decoration as BoxDecoration)
        .border! as Border;
    final TpColors colors = TpThemeData.dark().colors;
    await _pump(tester, const Color(0xFF5538E5));
    expect(border().top.color, colors.borderSubtle);

    await tester.enterText(find.byType(EditableText), '#12');
    await tester.pump();
    expect(border().top.color, colors.dangerText);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();
    expect(border().top.color, colors.borderSubtle,
        reason: 'the field shows the last color again');
    expect(_hexText(tester), '#FF5538E5');
  });

  testWidgets('what is being typed is not rewritten',
      (WidgetTester tester) async {
    final _HarnessState state = await _pump(tester, const Color(0xFF5538E5));

    await tester.enterText(find.byType(EditableText), '#fa0');
    await tester.pump();

    expect(state.color, const Color(0xFFFFAA00));
    expect(_hexText(tester), '#fa0');
    FocusManager.instance.primaryFocus?.unfocus();
    await tester.pump();
    expect(_hexText(tester), '#FFFFAA00');
  });

  testWidgets('the hue stops at both ends of its strip',
      (WidgetTester tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    await _pump(tester, const Color(0xFFFF0000));
    final FinderBase<SemanticsNode> hue = find.semantics.byLabel('Hue');

    tester.semantics.decrease(hue);
    await tester.pump();
    expect(tester.getSemantics(_semantics('Hue')).value, '0 degrees');

    await tester.tapAt(
        tester.getRect(_semantics('Hue')).centerRight - const Offset(1, 0));
    await tester.pump();
    expect(tester.getSemantics(_semantics('Hue')).value, '360 degrees');
    tester.semantics.increase(hue);
    await tester.pump();
    expect(tester.getSemantics(_semantics('Hue')).value, '360 degrees');
    semantics.dispose();
  });

  testWidgets('hue strip picks the hue under the pointer and keeps alpha',
      (WidgetTester tester) async {
    final _HarnessState state = await _pump(tester, const Color(0x80FF0000));
    final Rect hue = tester.getRect(_semantics('Hue'));

    await tester.tapAt(hue.centerLeft + Offset(hue.width / 2, 0));
    await tester.pump();
    final HSVColor mid = HSVColor.fromColor(state.emitted.last);
    expect(mid.hue, closeTo(180, 2));
    expect(state.emitted.last.a, closeTo(0x80 / 255, 0.001));

    await tester.tapAt(hue.centerRight - const Offset(1, 0));
    await tester.pump();
    expect(HSVColor.fromColor(state.emitted.last).hue,
        anyOf(closeTo(0, 2), closeTo(360, 2)));
  });

  testWidgets('opacity strip sets alpha; disabled alpha keeps colors opaque',
      (WidgetTester tester) async {
    final _HarnessState state = await _pump(tester, const Color(0xFF5538E5));
    final Rect alpha = tester.getRect(_semantics('Opacity'));
    await tester.tapAt(alpha.centerLeft + const Offset(1, 0));
    await tester.pump();
    expect(state.emitted.last.a, 0);

    final _HarnessState opaque =
        await _pump(tester, const Color(0x405538E5), enableAlpha: false);
    expect(_semantics('Opacity'), findsNothing);
    expect(find.text('100%'), findsNothing);
    expect(_hexText(tester), '#5538E5');
    await tester.tapAt(tester.getRect(_semantics('Hue')).center);
    await tester.pump();
    expect(opaque.emitted.last.a, 1);
    await tester.enterText(find.byType(EditableText), '#80112233');
    await tester.pump();
    expect(opaque.emitted, isNot(contains(const Color(0x80112233))));
  });

  testWidgets('arrow keys nudge the focused control',
      (WidgetTester tester) async {
    final _HarnessState state = await _pump(tester, const Color(0xFF808080));

    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pump();
    // Area: Right raises saturation by 1%, Shift+Up raises brightness 10%.
    final HSVColor start = HSVColor.fromColor(const Color(0xFF808080));
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
    await tester.pump();
    expect(HSVColor.fromColor(state.emitted.last).saturation,
        closeTo(start.saturation + 0.01, 0.005));
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.pump();
    expect(HSVColor.fromColor(state.emitted.last).value,
        closeTo(start.value + 0.10, 0.01));

    // Hue strip: Right moves 1% of the circle (3.6 degrees). Use a
    // saturated color, because 8-bit grays carry no hue.
    state.setExternal(const Color(0xFF5538E5));
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pump();
    final double hueBefore = HSVColor.fromColor(const Color(0xFF5538E5)).hue;
    final int countBefore = state.emitted.length;
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
    await tester.pump();
    expect(state.emitted.length, countBefore + 1);
    expect(HSVColor.fromColor(state.emitted.last).hue,
        closeTo(hueBefore + 3.6, 0.5));
  });

  testWidgets('a screen reader hears the value and what a step would make it',
      (WidgetTester tester) async {
    Future<void> expectValues(
        HSVColor color, String label, List<String> values) async {
      await tester.pumpWidget(const SizedBox());
      await _pump(tester, color.toColor());
      final SemanticsData data =
          tester.getSemantics(_semantics(label)).getSemanticsData();
      expect(<String>[
        data.value,
        data.increasedValue,
        data.decreasedValue
      ], values, reason: '$color');
    }

    const String area = 'Saturation and brightness';
    String at(int saturation, int brightness) =>
        'saturation $saturation%, brightness $brightness%';
    await expectValues(const HSVColor.fromAHSV(1, 0, 0.4, 0.6), area,
        <String>[at(40, 60), at(41, 61), at(39, 59)]);
    await expectValues(const HSVColor.fromAHSV(1, 0, 1, 1), area,
        <String>[at(100, 100), at(100, 100), at(99, 99)]);
    await expectValues(const HSVColor.fromAHSV(1, 0, 0, 0), area,
        <String>[at(0, 0), at(1, 1), at(0, 0)]);
    await expectValues(const HSVColor.fromAHSV(1, 120, 1, 1), 'Hue',
        <String>['120 degrees', '124 degrees', '116 degrees']);
    await expectValues(const HSVColor.fromAHSV(1, 0, 1, 1), 'Hue',
        <String>['0 degrees', '4 degrees', '0 degrees']);
    await expectValues(const HSVColor.fromAHSV(0.4, 0, 1, 1), 'Opacity',
        <String>['40%', '41%', '39%']);
    await expectValues(const HSVColor.fromAHSV(1, 0, 1, 1), 'Opacity',
        <String>['100%', '100%', '99%']);
    expect(find.text('100%'), findsOneWidget);
  });

  testWidgets('each arrow key moves one value, and ten times with Shift',
      (WidgetTester tester) async {
    final _HarnessState state = await _pump(tester, const Color(0xFF407F40));
    await tester
        .tapAt(tester.getCenter(_semantics('Saturation and brightness')));
    await tester.pump();
    Focus.of(tester.element(find
            .descendant(
                of: _semantics('Saturation and brightness'),
                matching: find.byType(CustomPaint))
            .first))
        .requestFocus();
    await tester.pump();

    Future<(double, double)> press(LogicalKeyboardKey key,
        {bool shift = false}) async {
      final HSVColor before = HSVColor.fromColor(state.color);
      if (shift) await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(key);
      if (shift) await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.pump();
      final HSVColor after = HSVColor.fromColor(state.color);
      return (
        (after.saturation - before.saturation) * 100,
        (after.value - before.value) * 100,
      );
    }

    for (final (LogicalKeyboardKey key, double saturation, double value)
        in <(LogicalKeyboardKey, double, double)>[
      (LogicalKeyboardKey.arrowLeft, -1, 0),
      (LogicalKeyboardKey.arrowRight, 1, 0),
      (LogicalKeyboardKey.arrowUp, 0, 1),
      (LogicalKeyboardKey.arrowDown, 0, -1),
    ]) {
      final (double ds, double dv) = await press(key);
      expect(ds, closeTo(saturation, 0.6), reason: key.keyLabel);
      expect(dv, closeTo(value, 0.6), reason: key.keyLabel);
      final (double ds10, double dv10) = await press(key, shift: true);
      expect(ds10, closeTo(saturation * 10, 0.6), reason: key.keyLabel);
      expect(dv10, closeTo(value * 10, 0.6), reason: key.keyLabel);
    }
  });

  testWidgets('a screen reader and the arrow keys step each control',
      (WidgetTester tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    final _HarnessState state = await _pump(tester, const Color(0x80407F40));
    HSVColor shown() => HSVColor.fromColor(state.color);
    final HSVColor start = shown();

    void step(String label, {required bool up}) {
      final node = find.semantics.byLabel(label);
      up ? tester.semantics.increase(node) : tester.semantics.decrease(node);
    }

    step('Opacity', up: true);
    await tester.pump();
    expect(shown().alpha, closeTo(start.alpha + 0.01, 0.003));
    step('Opacity', up: false);
    step('Opacity', up: false);
    await tester.pump();
    expect(shown().alpha, closeTo(start.alpha - 0.01, 0.003));

    step('Hue', up: true);
    await tester.pump();
    expect(shown().hue, closeTo(start.hue + 3.6, 1));
    step('Saturation and brightness', up: true);
    await tester.pump();
    expect(shown().saturation, closeTo(start.saturation + 0.01, 0.006));
    expect(shown().value, closeTo(start.value + 0.01, 0.006));
    step('Saturation and brightness', up: false);
    step('Saturation and brightness', up: false);
    await tester.pump();
    expect(shown().saturation, closeTo(start.saturation - 0.01, 0.006));
    expect(shown().value, closeTo(start.value - 0.01, 0.006));
    semantics.dispose();
  });

  testWidgets('exposes slider semantics with readable values',
      (WidgetTester tester) async {
    final SemanticsHandle handle = tester.ensureSemantics();
    await _pump(tester, const Color(0x805538E5));
    expect(
      tester.getSemantics(_semantics('Opacity')),
      matchesSemantics(
        label: 'Opacity',
        value: '50%',
        isSlider: true,
        isFocusable: true,
        hasFocusAction: true,
        hasIncreaseAction: true,
        hasDecreaseAction: true,
      ),
    );
    // #5538E5 sits at 250.06 degrees.
    expect(tester.getSemantics(_semantics('Hue')).value, '250 degrees');
    handle.dispose();
  });
}
