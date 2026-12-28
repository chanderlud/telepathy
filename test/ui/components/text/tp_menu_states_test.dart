import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show PointerScrollEvent;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../pixels.dart';
import '../../support.dart';

const Size _screen = Size(600, 400);

void main() {
  late MenuController controller;
  late FocusNode trigger;
  late List<String> events;

  setUp(() {
    controller = MenuController();
    trigger = FocusNode();
    addTearDown(trigger.dispose);
    events = <String>[];
  });

  TpMenuItem item(String label,
          {bool enabled = true, bool selected = false, Widget? leading}) =>
      TpMenuItem(
        key: ValueKey<String>(label),
        label: label,
        selected: selected,
        leading: leading,
        onPressed: enabled ? () => events.add(label) : null,
      );

  /// A focusable trigger at [alignment] with a menu of [rows].
  Future<void> show(WidgetTester tester, List<Widget> rows,
      {Alignment alignment = Alignment.topLeft,
      FakeViewPadding safeArea = FakeViewPadding.zero}) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = _screen;
    tester.view.padding = safeArea;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(tpTestApp(
      home: Align(
        alignment: alignment,
        child: TpContextMenu(
          controller: controller,
          menuChildren: rows,
          onOpen: () => events.add('opened'),
          onClose: () => events.add('closed'),
          builder: (BuildContext context, MenuController menu, _) =>
              TpPressable(
            focusNode: trigger,
            onPressed: menu.open,
            child: const SizedBox(width: 120, height: 40),
          ),
        ),
      ),
    ));
    await tester.pumpAndSettle();
  }

  Future<void> press(WidgetTester tester, LogicalKeyboardKey key,
      {String? character}) async {
    await tester.sendKeyEvent(key, character: character);
    await tester.pumpAndSettle();
  }

  /// Opens the menu from the keyboard, which focuses a row.
  Future<void> openByKey(WidgetTester tester) async {
    trigger.requestFocus();
    await tester.pumpAndSettle();
    await press(tester, LogicalKeyboardKey.enter);
    expect(controller.isOpen, isTrue);
  }

  Future<void> openByPointer(WidgetTester tester) async {
    await tester.tap(find.byType(TpContextMenu), kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();
    expect(controller.isOpen, isTrue);
  }

  String? focused(WidgetTester tester) {
    for (final Element row in find.byType(TpMenuItem).evaluate()) {
      final TpMenuItem widget = row.widget as TpMenuItem;
      if (Focus.of(tester.element(find.text(widget.label))).hasPrimaryFocus) {
        return widget.label;
      }
    }
    return null;
  }

  Rect panel(WidgetTester tester) => tester.getRect(find.byType(TpMenuPanel));

  testWidgets('a menu taller than the window follows the focused row',
      (WidgetTester tester) async {
    await show(tester, <Widget>[for (int i = 1; i <= 40; i++) item('Row $i')]);
    await openByKey(tester);
    final Rect menu = panel(tester);
    expect(menu.top, 8);
    expect(menu.bottom, _screen.height - 8);

    bool shown(String label) {
      final Rect row = tester.getRect(find.byKey(ValueKey<String>(label)));
      return row.top >= menu.top && row.bottom <= menu.bottom;
    }

    expect(shown('Row 1'), isTrue);
    expect(shown('Row 40'), isFalse);
    await press(tester, LogicalKeyboardKey.end);
    expect(focused(tester), 'Row 40');
    expect(shown('Row 40'), isTrue);
    await press(tester, LogicalKeyboardKey.home);
    expect(shown('Row 1'), isTrue);
    await press(tester, LogicalKeyboardKey.arrowUp);
    expect(shown('Row 40'), isTrue, reason: 'Up wraps from the first row');

    await tester.sendEventToBinding(PointerScrollEvent(
        position: menu.center, scrollDelta: const Offset(0, -5000)));
    await tester.pumpAndSettle();
    expect(shown('Row 1'), isTrue, reason: 'the wheel scrolls it too');
  });

  testWidgets('the keyboard follows rows that change while the menu is open',
      (WidgetTester tester) async {
    await show(tester, <Widget>[item('Copy'), item('Delete')]);
    await openByKey(tester);
    expect(focused(tester), 'Copy');

    // A row that appears on top is the first one, whenever it was added.
    await show(tester, <Widget>[item('Open'), item('Copy'), item('Delete')]);
    await press(tester, LogicalKeyboardKey.home);
    expect(focused(tester), 'Open');
    await press(tester, LogicalKeyboardKey.arrowDown);
    expect(focused(tester), 'Copy');

    // A row that is gone or was disabled is passed over.
    await show(tester, <Widget>[
      item('Open'),
      item('Copy', enabled: false),
      item('Rename'),
    ]);
    await press(tester, LogicalKeyboardKey.home);
    await press(tester, LogicalKeyboardKey.arrowDown);
    expect(focused(tester), 'Rename');
    await press(tester, LogicalKeyboardKey.arrowDown);
    expect(focused(tester), 'Open');
  });

  testWidgets('Up goes to the row above', (WidgetTester tester) async {
    await show(tester, <Widget>[item('Open'), item('Copy'), item('Delete')]);
    await openByKey(tester);
    await press(tester, LogicalKeyboardKey.end);
    expect(focused(tester), 'Delete');

    await press(tester, LogicalKeyboardKey.arrowUp);
    expect(focused(tester), 'Copy');
    await press(tester, LogicalKeyboardKey.arrowUp);
    expect(focused(tester), 'Open');
    await press(tester, LogicalKeyboardKey.arrowUp);
    expect(focused(tester), 'Delete');
  });

  testWidgets('Down starts at the selected row of a menu opened by pointer',
      (WidgetTester tester) async {
    for (final int selected in <int>[0, 2]) {
      await show(tester, <Widget>[
        for (int i = 0; i < 4; i++) item('Row $i', selected: i == selected),
      ]);
      await openByPointer(tester);
      expect(focused(tester), isNull);
      await press(tester, LogicalKeyboardKey.arrowDown);
      expect(focused(tester), 'Row $selected');
      await press(tester, LogicalKeyboardKey.arrowDown);
      expect(focused(tester), 'Row ${selected + 1}');
      await press(tester, LogicalKeyboardKey.escape);
    }

    await show(tester, <Widget>[item('First'), item('Last')]);
    await openByPointer(tester);
    await press(tester, LogicalKeyboardKey.arrowUp);
    expect(focused(tester), 'Last');
  });

  testWidgets('a menu without a usable row takes keys and closes',
      (WidgetTester tester) async {
    await show(tester, <Widget>[item('Copy', enabled: false)]);
    await openByKey(tester);

    await press(tester, LogicalKeyboardKey.arrowDown);
    await press(tester, LogicalKeyboardKey.end);
    await press(tester, LogicalKeyboardKey.keyC, character: 'c');
    await press(tester, LogicalKeyboardKey.keyC, character: 'c');
    expect(tester.takeException(), isNull);
    expect(focused(tester), isNull);

    await press(tester, LogicalKeyboardKey.escape);
    expect(controller.isOpen, isFalse);
    expect(trigger.hasPrimaryFocus, isTrue);
  });

  testWidgets('typing finds a row by its first letters, in either case',
      (WidgetTester tester) async {
    await show(tester, <Widget>[
      item('Copy'),
      item('Show in Folder'),
      item('Delete'),
      item('Rename Folder'),
    ]);
    await openByKey(tester);

    await press(tester, LogicalKeyboardKey.keyD, character: 'D');
    expect(focused(tester), 'Delete');
    await tester.pump(const Duration(seconds: 1));
    await press(tester, LogicalKeyboardKey.keyX, character: 'x');
    await press(tester, LogicalKeyboardKey.keyX, character: 'x');
    expect(tester.takeException(), isNull);
    expect(focused(tester), 'Delete', reason: 'nothing starts with x');

    // No label starts with f, so the words after the first count.
    await tester.pump(const Duration(seconds: 1));
    await press(tester, LogicalKeyboardKey.keyF, character: 'f');
    expect(focused(tester), 'Rename Folder');
    await press(tester, LogicalKeyboardKey.keyF, character: 'f');
    expect(focused(tester), 'Show in Folder');
  });

  testWidgets('keys that write nothing leave the focused row alone',
      (WidgetTester tester) async {
    await show(tester, <Widget>[item('Copy'), item('Delete')]);
    await openByKey(tester);
    for (final String character in <String>['\u0001', '\u007f', '\t']) {
      await press(tester, LogicalKeyboardKey.f1, character: character);
      expect(focused(tester), 'Copy');
    }
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await press(tester, LogicalKeyboardKey.keyD, character: 'd');
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    expect(focused(tester), 'Copy', reason: 'Ctrl+D is a shortcut');

    // Space runs the row. It is no letter to look for.
    await press(tester, LogicalKeyboardKey.space, character: ' ');
    expect(events, contains('Copy'));
  });

  testWidgets('Tab closes the menu and gives the focus back',
      (WidgetTester tester) async {
    await show(tester, <Widget>[item('Copy')]);
    await openByKey(tester);
    expect(events, <String>['opened']);

    await press(tester, LogicalKeyboardKey.tab);

    expect(events, <String>['opened', 'closed']);
    expect(trigger.hasPrimaryFocus, isTrue);
  });

  testWidgets('the focus goes back to where it was before each opening',
      (WidgetTester tester) async {
    await show(tester, <Widget>[item('Copy')]);
    await openByKey(tester);
    await press(tester, LogicalKeyboardKey.enter);
    expect(events, <String>['opened', 'closed', 'Copy']);
    expect(trigger.hasPrimaryFocus, isTrue);

    trigger.unfocus();
    await tester.pumpAndSettle();
    await openByPointer(tester);
    await press(tester, LogicalKeyboardKey.escape);
    expect(trigger.hasPrimaryFocus, isFalse,
        reason: 'it was not focused this time');
  });

  testWidgets('a menu opens above when only that side has room',
      (WidgetTester tester) async {
    final List<Widget> rows = <Widget>[item('Copy'), item('Delete')];
    await show(tester, rows);
    await openByPointer(tester);
    expect(panel(tester).top, 44);
    expect(panel(tester).left, 8, reason: 'it keeps off the edge');
    controller.close();

    await show(tester, rows, alignment: Alignment.bottomRight);
    await openByPointer(tester);
    expect(panel(tester).bottom, _screen.height - 44);
    expect(panel(tester).right, _screen.width - 8);
    controller.close();

    await show(tester, rows,
        alignment: Alignment.topRight,
        safeArea: const FakeViewPadding(right: 30));
    await openByPointer(tester);
    expect(panel(tester).right, _screen.width - 38,
        reason: 'it keeps off a notch');
  });

  testWidgets('a menu with room on both sides opens below',
      (WidgetTester tester) async {
    await show(tester, <Widget>[item('Copy')], alignment: Alignment.center);
    await openByPointer(tester);

    // The trigger is 40 px high, and the menu keeps 4 px off it.
    expect(panel(tester).top, _screen.height / 2 + 24);
  });

  testWidgets('a menu too tall for either side stays in the window',
      (WidgetTester tester) async {
    await show(tester, <Widget>[for (int i = 0; i < 8; i++) item('Row $i')],
        alignment: Alignment.center);
    await openByPointer(tester);

    expect(panel(tester).bottom, _screen.height - 8);
    expect(panel(tester).top, greaterThanOrEqualTo(8));
    controller.close();

    await show(tester, <Widget>[for (int i = 0; i < 40; i++) item('Row $i')],
        safeArea: const FakeViewPadding(top: 24, bottom: 34));
    await openByPointer(tester);
    expect(panel(tester).top, 24 + 8);
    expect(panel(tester).bottom, _screen.height - 34 - 8);
  });

  testWidgets('an open menu moves when the safe area changes',
      (WidgetTester tester) async {
    final List<Widget> rows = <Widget>[item('Copy')];
    await show(tester, rows);
    await openByPointer(tester);
    expect(panel(tester).left, 8);

    await show(tester, rows, safeArea: const FakeViewPadding(left: 40));

    expect(panel(tester).left, 48);
  });

  testWidgets('a row is high enough to press, and shows its icon',
      (WidgetTester tester) async {
    await show(tester, <Widget>[
      item('Copy', leading: const TpIcon(TpIcons.copy)),
      item('Delete'),
    ]);
    await openByPointer(tester);

    final double height =
        defaultTargetPlatform == TargetPlatform.android ? 48 : 32;
    expect(tester.getSize(find.byKey(const ValueKey<String>('Delete'))).height,
        height);
    expect(tester.getRect(find.byType(TpIcon)).right,
        lessThan(tester.getRect(find.text('Copy')).left));
    expect(tester.getRect(find.text('Copy')).left,
        greaterThan(tester.getRect(find.text('Delete')).left));
    controller.close();
    await tester.pumpAndSettle();
  },
      variant: const TargetPlatformVariant(
          <TargetPlatform>{TargetPlatform.linux, TargetPlatform.android}));

  testWidgets('a row lights up under the mouse, the keyboard and a press',
      (WidgetTester tester) async {
    final TpColors colors = TpThemeData.dark().colors;
    await show(tester, <Widget>[item('Copy'), item('Delete', selected: true)]);
    controller.open();
    await tester.pumpAndSettle();
    Offset spot(String label) =>
        tester.getRect(find.byKey(ValueKey<String>(label))).centerRight -
        const Offset(6, 0);
    Color onMenu(Color overlay) => Color.alphaBlend(overlay, colors.bgOverlay);
    Future<Color> at(String label) async =>
        (await Pixels.of(tester)).at(spot(label));

    expect(await at('Copy'), looksLike(colors.bgOverlay, tolerance: 2));
    expect(await at('Delete'),
        looksLike(onMenu(colors.menuSelected), tolerance: 2));

    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: spot('Copy'));
    addTearDown(mouse.removePointer);
    await tester.pumpAndSettle();
    final Color lit = onMenu(colors.menuHighlight);
    expect(await at('Copy'), looksLike(lit, tolerance: 2));
    await mouse.moveTo(Offset.zero);
    await tester.pumpAndSettle();
    expect(await at('Copy'), looksLike(colors.bgOverlay, tolerance: 2));

    // The first key goes to the selected row.
    await press(tester, LogicalKeyboardKey.home);
    await press(tester, LogicalKeyboardKey.home);
    expect(await at('Copy'), looksLike(lit, tolerance: 2));

    await mouse.down(spot('Copy'));
    await tester.pump(const Duration(milliseconds: 200));
    expect(await at('Copy'),
        looksLike(Color.alphaBlend(colors.pressedOverlay, lit), tolerance: 2));
    await mouse.up();
    await tester.pumpAndSettle();
    expect(events.last, 'Copy');
  });
}
