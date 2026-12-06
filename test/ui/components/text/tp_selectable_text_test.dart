import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/components/tp_context_menu.dart';
import 'package:telepathy/ui/components/tp_selectable_text.dart';
import 'package:telepathy/ui/components/tp_text_selection.dart';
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
    // Pages provide the app text style (Scaffold does today).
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
