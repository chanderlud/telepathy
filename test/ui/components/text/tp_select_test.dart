import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/app_shell_harness.dart';
import '../../../widgets/home/support/layout_harness.dart';

const List<TpSelectItem<String>> _devices = <TpSelectItem<String>>[
  TpSelectItem(value: 'default', label: 'Default'),
  TpSelectItem(value: 'yeti', label: 'Blue Yeti USB Microphone'),
  TpSelectItem(value: 'c920', label: 'HD Pro Webcam C920'),
  TpSelectItem(value: 'hdmi', label: 'HDMI Audio (LG UltraFine)'),
  TpSelectItem(value: 'bt', label: 'Ünïcødé Bluetooth 🎧', enabled: false),
];

final TargetPlatformVariant _desktop =
    TargetPlatformVariant.only(TargetPlatform.linux);

/// Pumps a select (and a field before it, to Tab from) whose choices are
/// recorded in [picked].
Future<void> _pumpSelect(
  WidgetTester tester, {
  required List<String> picked,
  String? value = 'yeti',
  bool enabled = true,
  List<TpSelectItem<String>> items = _devices,
  ValueChanged<String>? onSelected,
  FocusNode? focusNode,
}) async {
  await pumpInShell(
    tester,
    Align(
      alignment: Alignment.topLeft,
      child: Padding(
        padding: const EdgeInsets.all(30),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            const Focus(
                autofocus: true, child: SizedBox(width: 10, height: 10)),
            TpSelect<String>(
              label: 'Input Device',
              width: 300,
              items: items,
              value: value,
              enabled: enabled,
              focusNode: focusNode,
              onSelected: onSelected ?? picked.add,
            ),
          ],
        ),
      ),
    ),
    size: const Size(600, 500),
  );
  await tester.pumpAndSettle();
  // Let the chevron SVG decode outside the fake clock.
  await tester
      .runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
  await tester.pumpAndSettle();
}

Finder get _menu => find.byType(TpMenuPanel);

/// The value shown in the closed trigger.
String _shown(WidgetTester tester) {
  final Iterable<Text> texts = tester.widgetList<Text>(find.descendant(
      of: find.byType(TpSelect<String>), matching: find.byType(Text)));
  // The trigger renders the label (via the frame) and the value.
  return texts
      .map((Text t) => t.data)
      .where((String? d) => d != 'Input Device')
      .single!;
}

bool _rowFocused(WidgetTester tester, String label) => Focus.of(
        tester.element(find.descendant(of: _menu, matching: find.text(label))))
    .hasPrimaryFocus;

Future<void> _key(WidgetTester tester, LogicalKeyboardKey key) async {
  await tester.sendKeyEvent(key);
  await tester.pumpAndSettle();
}

Future<void> _focusTrigger(WidgetTester tester) async {
  await _key(tester, LogicalKeyboardKey.tab);
}

void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets('clicking opens the list under the trigger at its width',
      (tester) async {
    final List<String> picked = <String>[];
    await _pumpSelect(tester, picked: picked);
    expect(_shown(tester), 'Blue Yeti USB Microphone');

    await tester.tap(find.byType(TpSelect<String>),
        kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();

    final Rect trigger = tester.getRect(find.byType(TpSelect<String>));
    final Rect menu = tester.getRect(_menu);
    expect(menu.width, trigger.width);
    expect(menu.top, trigger.bottom + 4);
    final TpMenuItem current = tester.widget<TpMenuItem>(find.ancestor(
        of: find.descendant(
            of: _menu, matching: find.text('Blue Yeti USB Microphone')),
        matching: find.byType(TpMenuItem)));
    expect(current.selected, isTrue);

    await tester.tap(
        find.descendant(of: _menu, matching: find.text('HD Pro Webcam C920')));
    await tester.pumpAndSettle();
    expect(picked, <String>['c920']);
    expect(_menu, findsNothing);
    expect(_shown(tester), 'HD Pro Webcam C920');
  });

  testWidgets('an outside click closes the select and activates its target',
      (tester) async {
    final List<String> events = <String>[];
    await pumpInShell(
      tester,
      Row(
        mainAxisAlignment: MainAxisAlignment.spaceEvenly,
        children: <Widget>[
          TpSelect<String>(
            items: _devices,
            value: 'yeti',
            width: 250,
            onSelected: events.add,
          ),
          TpButton(
              label: 'Check microphone', onPressed: () => events.add('check')),
        ],
      ),
      size: const Size(600, 500),
    );
    await tester.tap(find.byType(TpSelect<String>));
    await tester.pumpAndSettle();
    expect(_menu, findsOneWidget);

    await tester.tap(find.text('Check microphone'));
    await tester.pumpAndSettle();
    expect(_menu, findsNothing);
    expect(events, <String>['check']);
  });

  testWidgets('Down opens with the current choice focused; Enter picks',
      (tester) async {
    final List<String> picked = <String>[];
    await _pumpSelect(tester, picked: picked);
    await _focusTrigger(tester);

    await _key(tester, LogicalKeyboardKey.arrowDown);
    expect(_menu, findsOneWidget);
    expect(_rowFocused(tester, 'Blue Yeti USB Microphone'), isTrue);

    await _key(tester, LogicalKeyboardKey.arrowDown);
    await _key(tester, LogicalKeyboardKey.arrowDown);
    expect(_rowFocused(tester, 'HDMI Audio (LG UltraFine)'), isTrue);
    await _key(tester, LogicalKeyboardKey.arrowDown);
    expect(_rowFocused(tester, 'Default'), isTrue,
        reason: 'the disabled last item is skipped and the list wraps');

    await _key(tester, LogicalKeyboardKey.enter);
    expect(picked, <String>['default']);
    expect(_shown(tester), 'Default');
    expect(_menu, findsNothing);
  }, variant: _desktop);

  testWidgets('Space and Enter open it too; Esc closes without a change',
      (tester) async {
    final List<String> picked = <String>[];
    final FocusNode trigger = FocusNode();
    addTearDown(trigger.dispose);
    await _pumpSelect(tester, picked: picked, focusNode: trigger);
    await _focusTrigger(tester);
    expect(trigger.hasPrimaryFocus, isTrue);

    for (final LogicalKeyboardKey opener in <LogicalKeyboardKey>[
      LogicalKeyboardKey.space,
      LogicalKeyboardKey.enter,
    ]) {
      await _key(tester, opener);
      expect(_menu, findsOneWidget, reason: '$opener opens');
      await _key(tester, LogicalKeyboardKey.arrowDown);
      await _key(tester, LogicalKeyboardKey.escape);
      expect(_menu, findsNothing);
      expect(trigger.hasPrimaryFocus, isTrue);
    }
    expect(picked, isEmpty);
    expect(_shown(tester), 'Blue Yeti USB Microphone');
  }, variant: _desktop);

  testWidgets('typing jumps to matching items', (tester) async {
    final List<String> picked = <String>[];
    await _pumpSelect(tester, picked: picked);
    await _focusTrigger(tester);
    await _key(tester, LogicalKeyboardKey.arrowDown);

    await _key(tester, LogicalKeyboardKey.keyH);
    expect(_rowFocused(tester, 'HD Pro Webcam C920'), isTrue);
    await _key(tester, LogicalKeyboardKey.keyD);
    await _key(tester, LogicalKeyboardKey.keyM);
    expect(_rowFocused(tester, 'HDMI Audio (LG UltraFine)'), isTrue,
        reason: '"hdm" refines the match');
    await tester.pump(const Duration(seconds: 1));

    await _key(tester, LogicalKeyboardKey.keyU);
    expect(_rowFocused(tester, 'Blue Yeti USB Microphone'), isTrue);
    await _key(tester, LogicalKeyboardKey.keyL);
    expect(_rowFocused(tester, 'HDMI Audio (LG UltraFine)'), isTrue);
    await tester.pump(const Duration(seconds: 1));

    await tester.sendKeyEvent(LogicalKeyboardKey.keyU, character: 'ü');
    await tester.pumpAndSettle();
    expect(_rowFocused(tester, 'HDMI Audio (LG UltraFine)'), isTrue,
        reason: 'Ünïcødé Bluetooth is disabled');
    await tester.pump(const Duration(seconds: 1));

    await _key(tester, LogicalKeyboardKey.enter);
    expect(picked, <String>['hdmi']);
  }, variant: _desktop);

  testWidgets('typing a surname focuses and selects the matching contact',
      (tester) async {
    final List<String> picked = <String>[];
    await pumpInShell(
      tester,
      Center(
        child: TpSelect<String>(
          label: 'Contact',
          value: 'ada',
          onSelected: picked.add,
          items: const <TpSelectItem<String>>[
            TpSelectItem(value: 'ada', label: 'Ada Lovelace'),
            TpSelectItem(value: 'hope', label: 'Hope Chen'),
            TpSelectItem(value: 'grace', label: 'Grace Hopper'),
            TpSelectItem(value: 'alan', label: 'Alan Turing'),
          ],
        ),
      ),
    );
    await tester.tap(find.byType(TpSelect<String>));
    await tester.pumpAndSettle();
    await _key(tester, LogicalKeyboardKey.home);
    await _key(tester, LogicalKeyboardKey.keyO);
    expect(_rowFocused(tester, 'Ada Lovelace'), isTrue,
        reason: '"o" occurs inside names but starts no word');
    await tester.pump(const Duration(seconds: 1));

    await _key(tester, LogicalKeyboardKey.keyH);
    await _key(tester, LogicalKeyboardKey.keyO);
    await _key(tester, LogicalKeyboardKey.keyP);
    expect(_rowFocused(tester, 'Hope Chen'), isTrue);

    await _key(tester, LogicalKeyboardKey.keyP);
    await _key(tester, LogicalKeyboardKey.keyE);
    await _key(tester, LogicalKeyboardKey.keyR);
    expect(_rowFocused(tester, 'Grace Hopper'), isTrue,
        reason: '"hopper" should focus Grace Hopper');
    await _key(tester, LogicalKeyboardKey.enter);
    expect(picked, <String>['grace']);
  }, variant: _desktop);

  testWidgets('a disabled select neither opens nor takes focus',
      (tester) async {
    final FocusNode trigger = FocusNode();
    addTearDown(trigger.dispose);
    await _pumpSelect(tester,
        picked: <String>[], enabled: false, focusNode: trigger);

    await tester.tap(find.byType(TpSelect<String>));
    await tester.pumpAndSettle();
    expect(_menu, findsNothing);

    await _focusTrigger(tester);
    expect(trigger.hasFocus, isFalse);
    await _key(tester, LogicalKeyboardKey.arrowDown);
    expect(_menu, findsNothing);
  }, variant: _desktop);

  testWidgets('an empty list or an unknown value shows no choice',
      (tester) async {
    await _pumpSelect(tester,
        picked: <String>[], items: const <TpSelectItem<String>>[]);
    expect(_shown(tester), '');
    await tester.tap(find.byType(TpSelect<String>));
    await tester.pumpAndSettle();
    expect(_menu, findsNothing);

    await _pumpSelect(tester, picked: <String>[], value: 'unplugged');
    expect(_shown(tester), '');
  });

  testWidgets('a new value from the parent replaces the shown choice',
      (tester) async {
    await _pumpSelect(tester, picked: <String>[], value: 'yeti');
    expect(_shown(tester), 'Blue Yeti USB Microphone');
    await _pumpSelect(tester, picked: <String>[], value: 'hdmi');
    expect(_shown(tester), 'HDMI Audio (LG UltraFine)');
  });

  testWidgets('a throwing onSelected still closes and shows the pick',
      (tester) async {
    await _pumpSelect(tester,
        picked: <String>[],
        onSelected: (String value) =>
            throw StateError('device $value disappeared'));
    await tester.tap(find.byType(TpSelect<String>));
    await tester.pumpAndSettle();
    await tester
        .tap(find.descendant(of: _menu, matching: find.text('Default')));
    await tester.pumpAndSettle();

    expect(tester.takeException(), isA<StateError>());
    expect(_menu, findsNothing);
    expect(_shown(tester), 'Default');
  });

  testWidgets('disabled items cannot be picked', (tester) async {
    final List<String> picked = <String>[];
    await _pumpSelect(tester, picked: picked);
    await tester.tap(find.byType(TpSelect<String>));
    await tester.pumpAndSettle();
    await tester.tap(find.descendant(
        of: _menu, matching: find.text('Ünïcødé Bluetooth 🎧')));
    await tester.pumpAndSettle();
    expect(picked, isEmpty);
    expect(_menu, findsOneWidget);
  });

  testWidgets('exposes its label, value, and expanded state', (tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    await _pumpSelect(tester, picked: <String>[]);
    expect(
      tester.getSemantics(find.descendant(
          of: find.byType(TpSelect<String>),
          matching: find.byType(TpPressable))),
      isSemantics(
        label: 'Input Device',
        value: 'Blue Yeti USB Microphone',
        isButton: true,
        hasExpandedState: true,
        isExpanded: false,
        isEnabled: true,
        hasEnabledState: true,
        isFocusable: true,
        hasTapAction: true,
        hasFocusAction: true,
      ),
    );
    semantics.dispose();
  }, variant: _desktop);

  testWidgets('trigger height follows platform density', (tester) async {
    await _pumpSelect(tester, picked: <String>[]);
    final double expected =
        defaultTargetPlatform == TargetPlatform.linux ? 48 : 56;
    expect(tester.getSize(find.byType(TpSelect<String>)).height, expected);
  },
      variant: const TargetPlatformVariant(
          <TargetPlatform>{TargetPlatform.linux, TargetPlatform.android}));
}
