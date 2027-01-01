import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../pixels.dart';
import '../../support.dart';

const List<TpSelectItem<String>> _devices = <TpSelectItem<String>>[
  TpSelectItem<String>(value: '', label: 'Default'),
  TpSelectItem<String>(value: 'yeti', label: 'Blue Yeti Stereo Microphone'),
  TpSelectItem<String>(value: 'jabra', label: 'Jabra Evolve2 65'),
];

void main() {
  Future<void> show(
    WidgetTester tester, {
    List<TpSelectItem<String>> items = _devices,
    bool enabled = true,
    String? label = 'Input Device',
    double? width,
    ValueChanged<String>? onSelected,
  }) =>
      tester.pumpWidget(tpTestApp(
        home: Center(
          child: TpSelect<String>(
            items: items,
            value: '',
            label: label,
            width: width,
            enabled: enabled,
            onSelected: onSelected ?? (String _) {},
          ),
        ),
      ));

  Finder trigger() => find.byType(TpSelect<String>);
  final Finder row = find.text('Jabra Evolve2 65').hitTestable();

  testWidgets('a list that is open when the select is disabled closes',
      (WidgetTester tester) async {
    final List<String> chosen = <String>[];
    await show(tester, onSelected: chosen.add);
    await tester.tap(trigger());
    await tester.pumpAndSettle();
    expect(row, findsOneWidget);

    // As when a call is accepted while the list of devices is open.
    await show(tester, enabled: false, onSelected: chosen.add);
    await tester.pumpAndSettle();

    expect(tester.takeException(), isNull);
    expect(row, findsNothing);
    expect(chosen, isEmpty);
  });

  testWidgets('a click on an open select closes it',
      (WidgetTester tester) async {
    await show(tester);
    await tester.tap(trigger(), kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();
    expect(row, findsOneWidget);

    await tester.tap(trigger(), kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();
    expect(row, findsNothing);
  });

  testWidgets('only Down, Enter and Space open a focused select',
      (WidgetTester tester) async {
    await show(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pumpAndSettle();
    for (final LogicalKeyboardKey key in <LogicalKeyboardKey>[
      LogicalKeyboardKey.arrowUp,
      LogicalKeyboardKey.keyJ,
      LogicalKeyboardKey.shiftLeft,
    ]) {
      await tester.sendKeyEvent(key);
      await tester.pumpAndSettle();
      expect(row, findsNothing, reason: key.keyLabel);
    }
    // The release of a key that was pressed elsewhere is not a press.
    await tester.sendKeyDownEvent(LogicalKeyboardKey.arrowUp);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.arrowUp);
    await tester.pumpAndSettle();
    expect(row, findsNothing);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pumpAndSettle();
    expect(row, findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pumpAndSettle();
    expect(row, findsOneWidget, reason: 'Down moves inside an open list');
  });

  testWidgets('a select without a width fits its longest choice and its label',
      (WidgetTester tester) async {
    double width() => tester.getSize(trigger()).width;

    await show(tester, label: null);
    final double fitted = width();
    await show(tester, label: null, items: _devices.reversed.toList());
    expect(width(), fitted, reason: 'the order of the choices does not matter');
    await show(tester, label: null, items: <TpSelectItem<String>>[
      _devices.first,
      _devices.last,
    ]);
    expect(width(), lessThan(fitted));

    const List<TpSelectItem<String>> short = <TpSelectItem<String>>[
      TpSelectItem<String>(value: '', label: ''),
    ];
    await show(tester, label: null, items: short);
    expect(width(), 112, reason: 'the narrowest select');
    await show(tester,
        label: 'Noise suppression while in a call', items: short);
    expect(width(), greaterThan(300));
  });

  testWidgets('a select shows hover, an open list and being disabled',
      (WidgetTester tester) async {
    final TpColors colors = TpThemeData.dark().colors;
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(600, 400);
    addTearDown(tester.view.reset);
    await show(tester, width: 300);
    await tester.pumpAndSettle();
    final Rect box = tester.getRect(trigger());
    final Offset edge = box.centerRight - const Offset(0.5, 0);
    final Offset inside = box.centerRight - const Offset(60, 0);
    Color onField(Color overlay) => Color.alphaBlend(overlay, colors.bgRaised);

    Pixels pixels = await Pixels.of(tester);
    expect(
        pixels.at(edge), looksLike(onField(colors.borderMuted), tolerance: 2));
    expect(pixels.at(inside), looksLike(colors.bgRaised, tolerance: 2));

    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: box.center);
    addTearDown(mouse.removePointer);
    await tester.pumpAndSettle();
    pixels = await Pixels.of(tester);
    expect(pixels.at(inside),
        looksLike(onField(colors.hoverOverlay), tolerance: 2));

    await tester.tapAt(box.center, kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();
    pixels = await Pixels.of(tester);
    expect(pixels.at(edge), looksLike(colors.accent));
    expect(pixels.at(edge - const Offset(1, 0)), looksLike(colors.accent));
    expect(pixels.at(inside), looksLike(colors.bgRaised, tolerance: 2));

    await mouse.moveTo(Offset.zero);
    await show(tester, width: 300, enabled: false);
    await tester.pumpAndSettle();
    pixels = await Pixels.of(tester);
    expect(
        pixels.at(edge), looksLike(onField(colors.borderSubtle), tolerance: 2));
  });

  testWidgets('the label of a select floats while a choice or the list shows',
      (WidgetTester tester) async {
    Future<void> showValue(String? value) => tester.pumpWidget(tpTestApp(
          home: Center(
            child: TpSelect<String>(
              items: _devices,
              value: value,
              label: 'Input Device',
              width: 300,
              onSelected: (String _) {},
            ),
          ),
        ));
    double labelTop() =>
        tester.getTopLeft(find.text('Input Device')).dy -
        tester.getTopLeft(trigger()).dy;

    await showValue(null);
    await tester.pumpAndSettle();
    expect(tester.getCenter(find.text('Input Device')).dy,
        closeTo(tester.getCenter(trigger()).dy, 1),
        reason: 'it rests where the choice will stand');
    await tester.tap(trigger());
    await tester.pumpAndSettle();
    expect(labelTop(), lessThan(2));
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(labelTop(), greaterThan(10));

    await showValue('yeti');
    await tester.pumpAndSettle();
    expect(labelTop(), lessThan(2));
  });
}
