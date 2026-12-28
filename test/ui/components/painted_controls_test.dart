import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/common/index.dart';

import '../pixels.dart';
import '../support.dart';

final TpColors _colors = TpThemeData.dark().colors;

/// [overlay] as it looks on the page behind the controls.
Color _onPage(Color overlay) => Color.alphaBlend(overlay, _colors.bgApp);

/// [border] as it looks on the fill of a field.
Color _onField(Color border) => Color.alphaBlend(border, _colors.bgRaised);

/// What the controls that draw themselves look like. Nothing else in the tree
/// tells a user where a slider stands or which color a strip offers.
void main() {
  Future<Pixels> show(WidgetTester tester, Widget control,
      {TpThemeData? theme}) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(600, 400);
    addTearDown(tester.view.reset);
    await tester
        .pumpWidget(tpTestApp(theme: theme, home: Center(child: control)));
    await tester.pumpAndSettle();
    return Pixels.of(tester);
  }

  Future<void> hover(WidgetTester tester, Offset position) async {
    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: Offset.zero);
    addTearDown(mouse.removePointer);
    await mouse.moveTo(position);
    await tester.pumpAndSettle();
  }

  group('a slider', () {
    Widget slider(double value) => SizedBox(
        width: 400, child: TpSlider(value: value, onChanged: (double _) {}));

    testWidgets('fills its track up to the thumb', (WidgetTester tester) async {
      Pixels pixels = await show(tester, slider(0.25));
      final Rect box = tester.getRect(find.byType(TpSlider));
      Offset on(double x, [double dy = 0]) =>
          Offset(box.left + x, box.center.dy + dy);

      expect(pixels.at(on(50)), looksLike(_colors.accent));
      expect(pixels.at(on(300)), looksLike(_colors.track));
      expect(pixels.at(on(300, -2)), looksLike(_colors.track));
      expect(pixels.at(on(300, -4)), looksLike(_colors.bgApp));
      expect(pixels.at(on(300, 3)), looksLike(_colors.bgApp));
      expect(pixels.at(on(100)), looksLike(_colors.accent));
      expect(pixels.at(on(107)), looksLike(_colors.textPrimary),
          reason: 'a light ring sets the thumb off from the track');
      expect(pixels.at(on(100, -7.5)), looksLike(_colors.textPrimary));
      expect(pixels.at(on(100, -12)), looksLike(_colors.bgApp));

      pixels = await show(tester, slider(0.75));
      expect(pixels.at(on(200)), looksLike(_colors.accent));
      expect(pixels.at(on(307)), looksLike(_colors.textPrimary));

      pixels = await show(tester, slider(0));
      expect(pixels.at(on(20)), looksLike(_colors.track));
    });

    testWidgets('follows the accent', (WidgetTester tester) async {
      const Color teal = Color(0xFF14B8A6);
      await show(tester, slider(0.5));
      final Pixels pixels = await show(tester, slider(0.5),
          theme: TpThemeData.dark(accent: teal));

      final Rect box = tester.getRect(find.byType(TpSlider));
      expect(pixels.at(box.centerLeft + const Offset(50, 0)), looksLike(teal));
      expect(pixels.at(box.center), looksLike(teal));
    });

    testWidgets('grows a halo under the mouse and a ring under the keyboard',
        (WidgetTester tester) async {
      await show(tester, slider(0.5));
      final Offset thumb = tester.getCenter(find.byType(TpSlider));

      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pumpAndSettle();
      Pixels pixels = await Pixels.of(tester);
      final TpFocusStyle focus = TpThemeData.dark().focus;
      final double ring = 9 + focus.gap + focus.width / 2;
      expect(pixels.at(thumb - Offset(0, ring)), looksLike(_colors.focusRing));
      expect(pixels.at(thumb - const Offset(0, 15)), looksLike(_colors.bgApp));

      FocusManager.instance.primaryFocus!.unfocus();
      await hover(tester, thumb);
      pixels = await Pixels.of(tester);
      expect(pixels.at(thumb - const Offset(0, 14)),
          looksLike(_onPage(_colors.accentSoft)));
    });
  });

  testWidgets('the focus ring surrounds a button without touching it',
      (WidgetTester tester) async {
    await show(tester, TpButton(label: 'Save', onPressed: () {}));
    final Rect button = tester.getRect(find.byType(TpButton));
    final TpFocusStyle focus = TpThemeData.dark().focus;
    final Offset ring =
        button.topCenter - Offset(0, focus.gap + focus.width / 2);
    expect((await Pixels.of(tester)).at(ring), looksLike(_colors.bgApp));

    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pumpAndSettle();
    final Pixels focused = await Pixels.of(tester);

    expect(focused.at(ring), looksLike(_colors.focusRing));
    expect(
        focused.at(button.centerLeft - Offset(focus.gap + focus.width / 2, 0)),
        looksLike(_colors.focusRing));
    expect(
        focused.at(button.topCenter - Offset(0, focus.gap + focus.width + 1)),
        looksLike(_colors.bgApp));
  });

  testWidgets('the bar of the tabs lies under the selected one',
      (WidgetTester tester) async {
    Pixels pixels = await show(
      tester,
      const SizedBox(
        width: 400,
        height: 200,
        child: TpTabs(
          tabs: <TpTab>[
            TpTab(icon: TpIcons.copy, label: 'Contacts'),
            TpTab(icon: TpIcons.trash, label: 'Chat'),
          ],
          children: <Widget>[SizedBox(), SizedBox()],
        ),
      ),
    );
    final Offset bar =
        tester.getTopLeft(find.byType(TpTabs)) + const Offset(100, 46.5);
    expect(pixels.at(bar), looksLike(_colors.accent));
    expect(pixels.at(bar - const Offset(18, 0)), looksLike(_colors.accent));
    expect(pixels.at(bar + const Offset(22, 0)), looksLike(_colors.bgApp));
    expect(pixels.at(bar - const Offset(0, 4)), looksLike(_colors.bgApp));
    expect(pixels.at(bar + const Offset(200, 0)), looksLike(_colors.bgApp));

    await tester.tap(find.bySemanticsLabel('Chat'));
    await tester.pumpAndSettle();
    pixels = await Pixels.of(tester);
    expect(pixels.at(bar), looksLike(_colors.bgApp));
    expect(pixels.at(bar + const Offset(200, 0)), looksLike(_colors.accent));
  });

  group('the outline of a text field', () {
    testWidgets('shows focus and leaves a gap for the floating label',
        (WidgetTester tester) async {
      Widget field({String? error, bool enabled = true}) => SizedBox(
            width: 300,
            child:
                TpTextField(label: 'Name', errorText: error, enabled: enabled),
          );
      Pixels pixels = await show(tester, field());
      final Rect box = tester.getRect(find.byType(TpTextField));
      final Offset left = box.centerLeft + const Offset(0.5, 0);
      final Offset top = box.topLeft + const Offset(200, 0.5);
      final Offset underLabel = box.topLeft + const Offset(11, 0.5);
      expect(pixels.at(left), looksLike(_onField(_colors.borderMuted)));
      expect(pixels.at(underLabel), looksLike(_onField(_colors.borderMuted)));
      expect(pixels.at(box.center), looksLike(_colors.bgRaised));
      expect(pixels.at(box.topLeft + const Offset(0.5, 0.5)),
          looksLike(_colors.bgApp),
          reason: 'the corners are round');

      await tester.tap(find.byType(TpTextField));
      await tester.pumpAndSettle();
      pixels = await Pixels.of(tester);
      for (final Offset edge in <Offset>[
        left,
        left + const Offset(1, 0),
        top,
        box.centerRight - const Offset(0.5, 0),
        box.bottomCenter - const Offset(0, 0.5),
      ]) {
        expect(pixels.at(edge), looksLike(_colors.accent), reason: '$edge');
      }
      expect(pixels.at(underLabel), looksLike(_colors.bgRaised),
          reason: 'the label sits in the outline');

      pixels = await show(tester, field(error: 'Name is required'));
      expect(pixels.at(box.topLeft + const Offset(0.5, 14)),
          looksLike(_colors.dangerText));

      pixels = await show(tester, field(enabled: false));
      expect(pixels.at(left), looksLike(_onField(_colors.borderSubtle)));
    });
  });

  group('the color picker', () {
    const Color color = Color(0xFF2E7D9A);
    final HSVColor hsv = HSVColor.fromColor(color);

    Widget picker(Color color) =>
        TpColorPicker(pickerColor: color, onColorChanged: (Color _) {});
    Rect control(WidgetTester tester, String label) =>
        tester.getRect(find.bySemanticsLabel(label));

    testWidgets('offers in its area what a press there picks',
        (WidgetTester tester) async {
      Pixels pixels = await show(tester, picker(color));
      final Rect area = control(tester, 'Saturation and brightness');
      void expectOffered(double hue) {
        for (final Offset spot in const <Offset>[
          Offset(0.1, 0.1),
          Offset(0.9, 0.1),
          Offset(0.1, 0.9),
          Offset(0.95, 0.8),
        ]) {
          expect(
              pixels.at(area.topLeft +
                  Offset(spot.dx * area.width, spot.dy * area.height)),
              looksLike(
                  HSVColor.fromAHSV(1, hue, spot.dx, 1 - spot.dy).toColor()),
              reason: '$spot at $hue');
        }
      }

      expectOffered(hsv.hue);
      final Offset thumb = area.topLeft +
          Offset(hsv.saturation * area.width, (1 - hsv.value) * area.height);
      expect(pixels.at(thumb), looksLike(color));
      expect(<Color>[
        for (double x = 6; x < 9; x += 0.5) pixels.at(thumb + Offset(x, 0)),
      ], contains(looksLike(const Color(0xFFFFFFFF), tolerance: 20)),
          reason: 'a white ring sets the thumb off from the area');
      expect(pixels.at(area.topLeft), looksLike(_colors.bgApp),
          reason: 'the corners are round');

      pixels = await show(tester, picker(const Color(0xFFE53935)));
      expectOffered(HSVColor.fromColor(const Color(0xFFE53935)).hue);
    });

    testWidgets('shows every hue and the opacity on its strips',
        (WidgetTester tester) async {
      Pixels pixels = await show(tester, picker(color));
      final Rect hues = control(tester, 'Hue');
      for (final double hue in const <double>[30, 90, 150, 270, 330]) {
        expect(
            pixels
                .at(Offset(hues.left + hue / 360 * hues.width, hues.center.dy)),
            looksLike(HSVColor.fromAHSV(1, hue, 1, 1).toColor(), tolerance: 10),
            reason: '$hue');
      }
      double thumbX(Rect strip, double fraction) =>
          strip.left + 9 + fraction * (strip.width - 18);
      expect(pixels.at(Offset(thumbX(hues, hsv.hue / 360), hues.center.dy)),
          looksLike(HSVColor.fromAHSV(1, hsv.hue, 1, 1).toColor()));
      expect(pixels.at(hues.topCenter + const Offset(0, 2)),
          looksLike(_colors.bgApp));
      void expectRing(Rect strip, double fraction) => expect(<Color>[
            for (double x = 6; x < 9; x += 0.5)
              pixels.at(Offset(thumbX(strip, fraction) - x, strip.center.dy)),
          ], contains(looksLike(const Color(0xFFFFFFFF), tolerance: 20)),
              reason: 'the thumb has the color of the strip below it');
      expectRing(hues, hsv.hue / 360);

      Rect opacity = control(tester, 'Opacity');
      expect(pixels.at(Offset(thumbX(opacity, 1), opacity.center.dy)),
          looksLike(color));
      expectRing(opacity, 1);
      final List<Color> clear = <Color>[
        for (double x = 5; x < 15; x++)
          pixels.at(Offset(opacity.left + x, opacity.center.dy)),
      ];
      expect(
          clear,
          allOf(contains(looksLike(const Color(0xFFBDBDBD), tolerance: 16)),
              contains(looksLike(const Color(0xFF757575), tolerance: 16))),
          reason: 'a checkerboard shows through where nothing is opaque');
      expect(pixels.at(Offset(opacity.left, opacity.center.dy - 5)),
          looksLike(_colors.bgApp, tolerance: 16),
          reason: 'the ends of the strip are round');

      pixels = await show(tester, picker(color.withAlpha(0)));
      opacity = control(tester, 'Opacity');
      final Offset nearEnd = opacity.centerRight - const Offset(8, 0);
      expect(pixels.at(nearEnd), looksLike(color, tolerance: 16),
          reason: 'the strip runs from clear to the opaque color');
    });

    testWidgets('previews a clear color on a checkerboard',
        (WidgetTester tester) async {
      Pixels pixels = await show(tester, picker(color));
      final Rect opacity = control(tester, 'Opacity');
      final Rect hues = control(tester, 'Hue');
      final Rect area = control(tester, 'Saturation and brightness');
      final Offset swatch =
          Offset(area.left + 20, (hues.top + opacity.bottom) / 2);
      Iterable<Color> around() => <Color>[
            for (double d = -10; d < 10; d++) pixels.at(swatch + Offset(d, 0)),
          ];
      expect(around(), everyElement(looksLike(color)));

      pixels = await show(tester, picker(color.withAlpha(0)));
      expect(around(), contains(looksLike(const Color(0xFFBDBDBD))));
      expect(around(), contains(looksLike(const Color(0xFF757575))));
    });
  });

  testWidgets('a spinner turns an accent arc on its track',
      (WidgetTester tester) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(600, 400);
    addTearDown(tester.view.reset);
    await tester.pumpWidget(tpTestApp(
        home: const Center(child: TpSpinner(semanticLabel: 'Connecting'))));
    final Rect box = tester.getRect(find.byType(TpSpinner));
    expect(box.size, const Size(36, 36));
    Future<List<Color>> quarters() async {
      final Pixels pixels = await Pixels.of(tester);
      return <Color>[
        for (final Offset side in const <Offset>[
          Offset(0.7, -0.7),
          Offset(0.7, 0.7),
          Offset(-0.7, 0.7),
          Offset(-0.7, -0.7),
        ])
          pixels.at(box.center + side * 16),
      ];
    }

    // The arc starts at the top and covers a little more than a quarter.
    final Matcher arc = looksLike(_colors.accent, tolerance: 12);
    final Matcher track = looksLike(_colors.bgRaised, tolerance: 12);
    expect(await quarters(), <Matcher>[arc, track, track, track]);
    await tester.pump(const Duration(milliseconds: 550));
    expect(await quarters(), <Matcher>[track, track, arc, track],
        reason: 'half a turn takes half of 1.1 seconds');
    expect(tester.getSemantics(find.byType(TpSpinner)),
        isSemantics(label: 'Connecting', isLiveRegion: true));
  });

  testWidgets('the outline of a field is closed and round at every corner',
      (WidgetTester tester) async {
    for (final bool floating in <bool>[false, true]) {
      final TextEditingController text =
          TextEditingController(text: floating ? 'Zoë' : '');
      addTearDown(text.dispose);
      final Pixels pixels = await show(
          tester,
          SizedBox(
              width: 300, child: TpTextField(label: 'Name', controller: text)));
      final Rect box = tester.getRect(find.byType(TpTextField));
      final Matcher line =
          looksLike(_onField(_colors.borderMuted), tolerance: 2);
      final double radius = TpThemeData.dark().radii.lg;
      for (final Offset point in <Offset>[
        Offset(box.left + 0.5, box.center.dy),
        Offset(box.right - 0.5, box.center.dy),
        Offset(box.center.dx, box.top + 0.5),
        Offset(box.center.dx, box.bottom - 0.5),
        Offset(box.left + radius + 1, box.bottom - 0.5),
        Offset(box.right - radius - 1, box.top + 0.5),
        Offset(box.right - radius - 1, box.bottom - 0.5),
        Offset(box.left + 0.5, box.top + radius + 1),
        Offset(box.left + 0.5, box.bottom - radius - 1),
        Offset(box.right - 0.5, box.top + radius + 1),
      ]) {
        expect(pixels.at(point), line, reason: '$point, floating $floating');
      }
      for (final Offset corner in <Offset>[
        box.topLeft + const Offset(0.5, 0.5),
        box.topRight + const Offset(-0.5, 0.5),
        box.bottomLeft + const Offset(0.5, -0.5),
        box.bottomRight - const Offset(0.5, 0.5),
      ]) {
        expect(pixels.at(corner), looksLike(_colors.bgApp, tolerance: 2));
      }

      // The gap is as wide as the label with 4 px on each side.
      final double label =
          floating ? tester.getSize(find.text('Name')).width * 0.75 : 0;
      bool open(double x) => !line.matches(
          pixels.at(Offset(box.left + x, box.top + 0.5)), <dynamic, dynamic>{});
      expect(open(12), floating);
      expect(open(14 + label + 6), isFalse);
      if (floating) expect(open(14 + label + 2), isTrue);
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('a field without a label has a closed outline',
      (WidgetTester tester) async {
    final Pixels pixels = await show(
        tester, const SizedBox(width: 300, child: TpTextField(hint: 'Port')));
    final Rect box = tester.getRect(find.byType(TpTextField));
    for (double x = 10; x < 290; x += 5) {
      expect(pixels.at(box.topLeft + Offset(x, 0.5)),
          looksLike(_onField(_colors.borderMuted), tolerance: 2),
          reason: '$x');
    }
  });

  testWidgets('controls take over an accent that changes',
      (WidgetTester tester) async {
    const Color teal = Color(0xFF14B8A6);
    const Widget controls = Column(
      mainAxisSize: MainAxisSize.min,
      children: <Widget>[
        TpSpinner(),
        SizedBox(
          width: 300,
          height: 100,
          child: TpTabs(
            tabs: <TpTab>[TpTab(icon: TpIcons.copy, label: 'Contacts')],
            children: <Widget>[SizedBox()],
          ),
        ),
      ],
    );
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(600, 400);
    addTearDown(tester.view.reset);
    await tester.pumpWidget(tpTestApp(home: const Center(child: controls)));
    await tester.pumpWidget(tpTestApp(
        theme: TpThemeData.dark(accent: teal),
        home: const Center(child: controls)));
    final Pixels pixels = await Pixels.of(tester);

    expect(
        pixels.at(
            tester.getCenter(find.byType(TpSpinner)) + const Offset(11, -11)),
        looksLike(teal, tolerance: 12));
    expect(
        pixels.at(tester.getRect(find.byType(TpTabs)).topCenter +
            const Offset(0, 46.5)),
        looksLike(teal));
  });

  testWidgets('an avatar is a round accent disc', (WidgetTester tester) async {
    final Pixels pixels =
        await show(tester, const TpAvatar(radius: 17, child: SizedBox()));
    final Rect box = tester.getRect(find.byType(TpAvatar));
    expect(box.size, const Size(34, 34));
    expect(pixels.at(box.center), looksLike(_colors.accent));
    expect(
        pixels.at(box.topLeft + const Offset(2, 2)), looksLike(_colors.bgApp));
  });

  testWidgets('the level meter lights the bars below the level',
      (WidgetTester tester) async {
    Pixels pixels =
        await show(tester, const AudioLevel(level: 0.5, numRectangles: 11));
    final Rect box = tester.getRect(find.byType(AudioLevel));
    Color bar(int index) =>
        pixels.at(box.centerLeft + Offset(index * 13 + 4, 0));

    expect(bar(0), looksLike(_colors.meterLow));
    expect(bar(5), looksLike(_colors.meterMid));
    expect(bar(6), looksLike(_colors.track));
    expect(bar(10), looksLike(_colors.track));
    expect(pixels.at(box.centerLeft + const Offset(10.5, 0)),
        looksLike(_colors.bgApp),
        reason: 'the bars stand apart');
    expect(pixels.at(box.centerLeft + const Offset(11 * 13 + 4, 0)),
        looksLike(_colors.bgApp),
        reason: 'there are no more bars than asked for');
    expect(box.width, 11 * 13);

    pixels = await show(tester, const AudioLevel(level: 1, numRectangles: 11));
    expect(bar(10), looksLike(_colors.meterHigh));
    pixels = await show(tester, const AudioLevel(level: 0, numRectangles: 11));
    expect(bar(0), looksLike(_colors.track));
  });

  testWidgets('the level meter moves without anything else on the page',
      (WidgetTester tester) async {
    final ValueNotifier<double> level = ValueNotifier<double>(0);
    addTearDown(level.dispose);
    Pixels pixels = await show(
        tester,
        ValueListenableBuilder<double>(
          valueListenable: level,
          builder: (_, double level, __) =>
              AudioLevel(level: level, numRectangles: 11),
        ));
    final Offset first =
        tester.getRect(find.byType(AudioLevel)).centerLeft + const Offset(4, 0);
    expect(pixels.at(first), looksLike(_colors.track));

    level.value = 1;
    await tester.pump();
    pixels = await Pixels.of(tester);

    expect(pixels.at(first), looksLike(_colors.meterLow));
  });

  testWidgets('the loss chart is empty without samples and flat without loss',
      (WidgetTester tester) async {
    Pixels pixels = await show(
        tester,
        const GradientMiniLineChart(
            values: <int>[], version: 0, maxValue: 0, strokeWidth: 4));
    final Rect box = tester.getRect(find.byType(GradientMiniLineChart));
    expect(tester.takeException(), isNull);
    expect(pixels.at(box.bottomCenter - const Offset(0, 1.5)),
        looksLike(_colors.bgApp));

    pixels = await show(
        tester,
        const GradientMiniLineChart(
            values: <int>[0, 0, 0], version: 1, maxValue: 0, strokeWidth: 4));
    expect(pixels.at(box.bottomCenter - const Offset(0, 1.5)),
        looksLike(_colors.meterLow, tolerance: 14));
  });

  testWidgets('the loss chart draws each value at its height and color',
      (WidgetTester tester) async {
    Widget chart(List<int> values, int version) => GradientMiniLineChart(
        values: values, version: version, maxValue: 10, strokeWidth: 4);

    Pixels pixels = await show(tester, chart(<int>[10, 10, 5, 0, 0], 1));
    final Rect box = tester.getRect(find.byType(GradientMiniLineChart));
    Color at(double x, double y) => pixels.at(box.topLeft + Offset(x, y));
    expect(at(30, 1.5), looksLike(_colors.meterHigh, tolerance: 14));
    expect(at(125, 25), looksLike(_colors.meterMid, tolerance: 14));
    expect(at(220, 48.5), looksLike(_colors.meterLow, tolerance: 14));
    expect(at(30, 25), looksLike(_colors.bgApp));
    expect(at(220, 1.5), looksLike(_colors.bgApp));

    pixels = await show(tester, chart(<int>[0, 0, 5, 10, 10], 2));
    expect(at(30, 1.5), looksLike(_colors.bgApp));
    expect(at(220, 1.5), looksLike(_colors.meterHigh, tolerance: 14));
    expect(at(6, 5), looksLike(_colors.bgApp),
        reason: 'the line starts at the first value');
  });
}
