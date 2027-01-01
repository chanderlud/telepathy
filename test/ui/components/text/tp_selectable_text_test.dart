import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/app_shell_harness.dart';
import '../../../widgets/home/support/layout_harness.dart';
import 'support/clipboard.dart';

const String _message = 'Grüße aus Köln 🍺 — see you at 9?';

final TargetPlatformVariant _desktop =
    TargetPlatformVariant.only(TargetPlatform.linux);

Future<void> _pump(WidgetTester tester, Widget child) async {
  await pumpInShell(
    tester,
    // Pages provide the app text style.
    Builder(
      builder: (BuildContext context) => DefaultTextStyle(
        style: context.tp.type.base,
        child: Align(
          alignment: Alignment.topLeft,
          child: Padding(padding: const EdgeInsets.all(30), child: child),
        ),
      ),
    ),
    size: const Size(600, 400),
  );
  await tester.pumpAndSettle();
}

Future<void> _shortcut(WidgetTester tester, LogicalKeyboardKey key) async {
  await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
  await tester.sendKeyEvent(key);
  await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
  await tester.pumpAndSettle();
}

void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets('Tab skips message rows between buttons', (tester) async {
    final FocusNode before = FocusNode(debugLabel: 'Previous conversation');
    final FocusNode after = FocusNode(debugLabel: 'Reply');
    addTearDown(before.dispose);
    addTearDown(after.dispose);
    await _pump(
      tester,
      Column(mainAxisSize: MainAxisSize.min, children: <Widget>[
        TpButton(
            label: 'Previous conversation',
            focusNode: before,
            autofocus: true,
            onPressed: () {}),
        const TpSelectableText('Ada sent the room invitation.'),
        const TpSelectableText(_message),
        TpButton(label: 'Reply', focusNode: after, onPressed: () {}),
      ]),
    );
    expect(before.hasPrimaryFocus, isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pumpAndSettle();
    expect(FocusManager.instance.primaryFocus, same(after));

    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.pumpAndSettle();
    expect(FocusManager.instance.primaryFocus, same(before));
  }, variant: _desktop);

  testWidgets('a semantics long press focuses the chosen message',
      (tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    final MockClipboard clipboard = MockClipboard(tester);
    addTearDown(clipboard.dispose);
    await _pump(
        tester,
        const Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            TpSelectableText('Ada sent the room invitation.'),
            TpSelectableText(_message),
          ],
        ));
    final Finder message = find.text(_message);
    final SemanticsNode node = tester.getSemantics(message);
    expect(
        node.getSemanticsData().hasAction(SemanticsAction.longPress), isTrue);
    expect(node.label, _message);
    final FocusNode focus = Focus.of(tester.element(message));
    expect(focus.hasFocus, isFalse);

    node.owner!.performAction(node.id, SemanticsAction.longPress);
    await tester.pumpAndSettle();
    expect(focus.hasPrimaryFocus, isTrue);
    final Finder copy = find.text('Copy');
    expect(copy, findsOneWidget);
    final SemanticsNode action = tester.getSemantics(copy);
    expect(action.getSemanticsData().hasAction(SemanticsAction.tap), isTrue);
    action.owner!.performAction(action.id, SemanticsAction.tap);
    await tester.pumpAndSettle();
    expect(clipboard.text, _message);
    semantics.dispose();
  },
      variant: const TargetPlatformVariant(<TargetPlatform>{
        TargetPlatform.android,
        TargetPlatform.iOS,
      }));

  testWidgets('Android copy preview confirms success but never masks a failure',
      (tester) async {
    final List<Object?> writes = [];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        const MethodChannel('telepathy/clipboard'), (call) async => true);
    tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.setData') {
        writes.add(call.arguments);
        if (writes.length > 1) throw PlatformException(code: 'clipboard-busy');
      }
      return null;
    });
    const String text = 'Send notes today';
    await _pump(tester, const TpSelectableText(text));
    Future<void> copyWord() async {
      await tester.longPress(find.text(text));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Copy'));
      await tester.pumpAndSettle();
      expect(find.byType(TpTextSelectionToolbar), findsNothing);
    }

    await copyWord();
    expect(writes.single, {'text': 'notes'});
    expect(find.text('Text copied'), findsNothing);

    await copyWord();
    expect(writes, hasLength(2));
    expect(find.text('Could not copy text'), findsOneWidget);
    expect(find.text('Text copied'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.android));

  testWidgets('click, select all, and copy through the keyboard',
      (tester) async {
    final MockClipboard clipboard = MockClipboard(tester);
    addTearDown(clipboard.dispose);
    await _pump(tester, const TpSelectableText(_message));

    await tester.tapAt(tester.getCenter(find.byType(TpSelectableText)),
        kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();
    await _shortcut(tester, LogicalKeyboardKey.keyA);
    await _shortcut(tester, LogicalKeyboardKey.keyC);

    expect(clipboard.text, _message);
  }, variant: _desktop);

  testWidgets('dragging selects exactly the dragged-over word', (tester) async {
    final MockClipboard clipboard = MockClipboard(tester);
    addTearDown(clipboard.dispose);
    await _pump(tester, const TpSelectableText('alpha beta gamma'));
    final RenderParagraph paragraph = tester.renderObject<RenderParagraph>(
        find.descendant(
            of: find.text('alpha beta gamma'),
            matching: find.byType(RichText)));
    Offset caret(int offset) => paragraph.localToGlobal(
        paragraph.getOffsetForCaret(TextPosition(offset: offset), Rect.zero) +
            Offset(0, paragraph.size.height / 2));

    // From just inside the "b" of "beta" to just inside its final "a".
    final TestGesture mouse = await tester.startGesture(
        caret(6) + const Offset(1, 0),
        kind: PointerDeviceKind.mouse);
    await tester.pump();
    final Offset start = caret(6) + const Offset(1, 0);
    final Offset end = caret(10) - const Offset(1, 0);
    for (int step = 1; step <= 4; step++) {
      await mouse.moveTo(Offset.lerp(start, end, step / 4)!);
      await tester.pump();
    }
    await mouse.up();
    await tester.pumpAndSettle();
    await _shortcut(tester, LogicalKeyboardKey.keyC);

    expect(clipboard.text, 'beta');
  }, variant: _desktop);

  testWidgets('right click offers Copy and Select all, Copy once selected',
      (tester) async {
    final MockClipboard clipboard = MockClipboard(tester);
    addTearDown(clipboard.dispose);
    await _pump(tester, const TpSelectableText(_message));

    await tester.tapAt(tester.getCenter(find.byType(TpSelectableText)),
        buttons: kSecondaryButton, kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();
    expect(find.byType(TpTextSelectionToolbar), findsOneWidget);
    Map<String, bool> rows() => <String, bool>{
          for (final TpMenuItem item
              in tester.widgetList<TpMenuItem>(find.byType(TpMenuItem)))
            item.label: item.onPressed != null,
        };
    expect(rows(), <String, bool>{'Copy': false, 'Select all': true});

    await tester.tap(find.text('Select all'));
    await tester.pumpAndSettle();
    await tester.tapAt(tester.getCenter(find.byType(TpSelectableText)),
        buttons: kSecondaryButton, kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();
    expect(rows(), <String, bool>{'Copy': true, 'Select all': true});
    await tester.tap(find.text('Copy'));
    await tester.pumpAndSettle();

    expect(clipboard.text, _message);
    expect(find.text('Text copied'), findsOneWidget);
    expect(find.byType(TpTextSelectionToolbar), findsNothing);
  }, variant: _desktop);

  testWidgets('copy with nothing selected leaves the clipboard alone',
      (tester) async {
    final MockClipboard clipboard =
        MockClipboard(tester, text: 'earlier clipboard');
    addTearDown(clipboard.dispose);
    await _pump(tester, const TpSelectableText(''));
    expect(tester.getSize(find.byType(TpSelectableText)).width, 0);

    await tester.tapAt(tester.getTopLeft(find.byType(TpSelectableText)),
        kind: PointerDeviceKind.mouse);
    await _shortcut(tester, LogicalKeyboardKey.keyC);
    expect(clipboard.text, 'earlier clipboard');
  }, variant: _desktop);

  testWidgets('uses the theme selection color unless one is given',
      (tester) async {
    await _pump(
      tester,
      const Column(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          TpSelectableText('received', key: Key('received')),
          TpSelectableText('sent',
              key: Key('sent'), selectionColor: Color(0x802196F3)),
        ],
      ),
    );
    Color? selectionColorOf(String key) =>
        DefaultSelectionStyle.of(tester.element(find.descendant(
                of: find.byKey(Key(key)), matching: find.byType(Text))))
            .selectionColor;
    expect(selectionColorOf('received'), TpThemeData.dark().colors.selection);
    expect(selectionColorOf('sent'), const Color(0x802196F3));
  });
}
