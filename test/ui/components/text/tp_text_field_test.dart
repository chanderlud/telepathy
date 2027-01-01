import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/app_shell_harness.dart';
import '../../../widgets/home/support/layout_harness.dart';
import 'support/clipboard.dart';

final TargetPlatformVariant _desktop =
    TargetPlatformVariant.only(TargetPlatform.linux);

Future<void> _pump(WidgetTester tester, Widget field) async {
  await pumpInShell(
    tester,
    Align(
      alignment: Alignment.topLeft,
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: SizedBox(width: 320, child: field),
      ),
    ),
    size: const Size(600, 500),
  );
  await tester.pumpAndSettle();
}

EditableTextState _editable(WidgetTester tester, [Finder? within]) =>
    tester.state<EditableTextState>(within == null
        ? find.byType(EditableText)
        : find.descendant(of: within, matching: find.byType(EditableText)));

Future<void> _shortcut(WidgetTester tester, LogicalKeyboardKey key) async {
  await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
  await tester.sendKeyEvent(key);
  await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
  await tester.pumpAndSettle();
}

Future<void> _rightClick(WidgetTester tester, Offset position) async {
  await tester.tapAt(position,
      buttons: kSecondaryButton, kind: PointerDeviceKind.mouse);
  await tester.pumpAndSettle();
}

/// Label and enabled state of every row in the open text menu.
Map<String, bool> _menuRows(WidgetTester tester) => <String, bool>{
      for (final TpMenuItem item in tester.widgetList<TpMenuItem>(
          find.descendant(
              of: find.byType(TpTextSelectionToolbar),
              matching: find.byType(TpMenuItem))))
        item.label: item.onPressed != null,
    };

/// Rendered height of the label text; 16 at rest, 12 when floating.
double _labelHeight(WidgetTester tester, String label) =>
    tester.getRect(find.text(label)).height;

void main() {
  setUpAll(Harness.loadAppFont);

  group('typing and submit', () {
    testWidgets('typing unicode updates the controller and floats the label',
        (tester) async {
      final TextEditingController controller = TextEditingController();
      addTearDown(controller.dispose);
      final List<String> changes = <String>[];
      await _pump(
          tester,
          TpTextField(
              label: 'Nickname',
              controller: controller,
              onChanged: changes.add));
      expect(_labelHeight(tester, 'Nickname'), moreOrLessEquals(16));

      await tester.enterText(find.byType(TpTextField), 'Zoë 🦊 Ångström');
      await tester.pumpAndSettle();

      expect(controller.text, 'Zoë 🦊 Ångström');
      expect(changes, <String>['Zoë 🦊 Ångström']);
      expect(_labelHeight(tester, 'Nickname'), moreOrLessEquals(12));
    });

    testWidgets('the label returns to rest when cleared and unfocused',
        (tester) async {
      final TextEditingController controller =
          TextEditingController(text: 'bob');
      addTearDown(controller.dispose);
      await _pump(
          tester, TpTextField(label: 'Nickname', controller: controller));
      expect(_labelHeight(tester, 'Nickname'), moreOrLessEquals(12));

      controller.clear();
      await tester.pumpAndSettle();
      expect(_labelHeight(tester, 'Nickname'), moreOrLessEquals(16));
    });

    testWidgets('done submits the current text, empty included',
        (tester) async {
      final List<String> submitted = <String>[];
      await _pump(
          tester, TpTextField(label: 'Peer ID', onSubmitted: submitted.add));

      await tester.enterText(find.byType(TpTextField), '');
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.enterText(find.byType(TpTextField), '12D3KooW…');
      await tester.testTextInput.receiveAction(TextInputAction.done);

      expect(submitted, <String>['', '12D3KooW…']);
    });

    testWidgets('a multi-line field grows and newline does not submit',
        (tester) async {
      final List<String> submitted = <String>[];
      final TextEditingController controller = TextEditingController();
      addTearDown(controller.dispose);
      await _pump(
          tester,
          TpTextField.bare(
              hint: 'Message',
              maxLines: 4,
              minLines: 1,
              controller: controller,
              onSubmitted: submitted.add));

      expect(tester.getSize(find.byType(TpTextField)).height, 48);
      await tester.enterText(
          find.byType(TpTextField), 'first line\nsecond line\nthird line');
      await tester.testTextInput.receiveAction(TextInputAction.newline);
      await tester.pumpAndSettle();

      expect(submitted, isEmpty);
      expect(controller.text, 'first line\nsecond line\nthird line');
      // Three 24 px lines plus 12 px above and below.
      expect(tester.getSize(find.byType(TpTextField)).height, 96);
    });

    testWidgets('a throwing onChanged is reported and the edit still lands',
        (tester) async {
      final TextEditingController controller = TextEditingController();
      addTearDown(controller.dispose);
      await _pump(
          tester,
          TpTextField(
              label: 'Listen Port',
              controller: controller,
              onChanged: (String value) =>
                  throw FormatException('not a port', value)));

      await tester.enterText(find.byType(TpTextField), 'abc');
      await tester.pumpAndSettle();

      expect(tester.takeException(), isA<FormatException>());
      expect(controller.text, 'abc');
      expect(_editable(tester).widget.focusNode.hasFocus, isTrue);
    });
  });

  group('states', () {
    testWidgets('obscured text renders bullets and cannot be copied',
        (tester) async {
      final MockClipboard clipboard =
          MockClipboard(tester, text: 'previous clipboard');
      addTearDown(clipboard.dispose);
      await _pump(
          tester,
          TpTextField(
              label: 'Password',
              obscureText: true,
              maxLines: 4,
              controller: TextEditingController(text: 'hunter2')));

      final RenderEditable render = _editable(tester).renderEditable;
      expect(render.text!.toPlainText(), isNot(contains('hunter2')));
      expect(render.text!.toPlainText().length, 'hunter2'.length);
      expect(_editable(tester).widget.maxLines, 1,
          reason: 'obscured fields are always one line');

      await tester.tap(find.byType(TpTextField));
      await _shortcut(tester, LogicalKeyboardKey.keyA);
      await _shortcut(tester, LogicalKeyboardKey.keyC);
      expect(clipboard.text, 'previous clipboard');
    }, variant: _desktop);

    testWidgets('error text shows below and clears when removed',
        (tester) async {
      const String error = 'Port must be between 1 and 65535';
      Widget field(String? errorText) => TpTextField(
            label: 'Listen Port',
            controller: TextEditingController(text: '70000'),
            errorText: errorText,
          );
      await _pump(tester, field(error));
      final double withError = tester.getSize(find.byType(TpTextField)).height;
      expect(find.text(error), findsOneWidget);
      expect(tester.getTopLeft(find.text(error)).dy,
          greaterThan(tester.getTopLeft(find.byType(TpTextField)).dy + 47));

      await _pump(tester, field(null));
      expect(find.text(error), findsNothing);
      expect(tester.getSize(find.byType(TpTextField)).height, 48);
      expect(withError, 68);
    });

    testWidgets('an empty error message still marks the field as invalid',
        (tester) async {
      await _pump(tester, const TpTextField(label: 'Peer ID', errorText: ''));
      final Text label = tester.widget<Text>(find.text('Peer ID'));
      expect(label.style!.color, TpThemeData.dark().colors.dangerText);
    });

    testWidgets('hovering an errored field darkens its label', (tester) async {
      await _pump(tester,
          const TpTextField(label: 'Listen Port', errorText: 'Required'));
      final Color danger = TpThemeData.dark().colors.dangerText;
      expect(
          tester.widget<Text>(find.text('Listen Port')).style!.color, danger);

      final TestGesture mouse =
          await tester.createGesture(kind: PointerDeviceKind.mouse);
      addTearDown(mouse.removePointer);
      await mouse.addPointer(location: Offset.zero);
      await mouse.moveTo(tester.getCenter(find.byType(TpTextField)));
      await tester.pumpAndSettle();

      final Color hovered =
          tester.widget<Text>(find.text('Listen Port')).style!.color!;
      expect(hovered, isNot(danger));
      expect(hovered.r, lessThan(danger.r));
    });

    testWidgets('a disabled field ignores taps, typing, and Tab',
        (tester) async {
      final FocusNode before = FocusNode();
      final FocusNode disabled = FocusNode();
      final FocusNode after = FocusNode();
      addTearDown(before.dispose);
      addTearDown(disabled.dispose);
      addTearDown(after.dispose);
      final List<String> changes = <String>[];
      await _pump(
        tester,
        Column(mainAxisSize: MainAxisSize.min, children: <Widget>[
          TpTextField(label: 'Nickname', focusNode: before),
          TpTextField(
              key: const Key('disabled'),
              label: 'DNS Endpoint',
              enabled: false,
              focusNode: disabled,
              onChanged: changes.add,
              controller: TextEditingController(text: '1.1.1.1:53')),
          TpTextField(label: 'Pkarr Relay', focusNode: after),
        ]),
      );

      await tester.tap(find.byKey(const Key('disabled')));
      await tester.pumpAndSettle();
      expect(disabled.hasFocus, isFalse);
      expect(tester.testTextInput.isVisible, isFalse);

      before.requestFocus();
      await tester.pumpAndSettle();
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pumpAndSettle();
      expect(after.hasFocus, isTrue);
      expect(changes, isEmpty);
      expect(find.text('1.1.1.1:53'), findsOneWidget);
    }, variant: _desktop);

    testWidgets('Tab and Shift+Tab move between fields', (tester) async {
      final FocusNode name = FocusNode();
      final FocusNode peer = FocusNode();
      addTearDown(name.dispose);
      addTearDown(peer.dispose);
      await _pump(
        tester,
        Column(mainAxisSize: MainAxisSize.min, children: <Widget>[
          TpTextField(label: 'Room name', focusNode: name, autofocus: true),
          TpTextField(label: 'Peer ID', focusNode: peer),
        ]),
      );
      expect(name.hasFocus, isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pumpAndSettle();
      expect(peer.hasFocus, isTrue);

      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.pumpAndSettle();
      expect(name.hasFocus, isTrue);
    }, variant: _desktop);

    testWidgets('label and hint are exposed to assistive technology',
        (tester) async {
      final SemanticsHandle semantics = tester.ensureSemantics();
      await _pump(tester,
          const TpTextField(label: 'Peer ID', hint: 'string encoded peer ID'));
      expect(
        tester.getSemantics(find.byType(EditableText)),
        isSemantics(
          label: 'Peer ID',
          hint: 'string encoded peer ID',
          isTextField: true,
          isEnabled: true,
          hasEnabledState: true,
        ),
      );
      semantics.dispose();
    });
  });

  group('desktop selection', () {
    testWidgets('select all, copy, cut, and paste through shortcuts',
        (tester) async {
      final MockClipboard clipboard = MockClipboard(tester);
      addTearDown(clipboard.dispose);
      final TextEditingController controller =
          TextEditingController(text: 'Grüße aus Köln 🍺');
      addTearDown(controller.dispose);
      await _pump(
          tester, TpTextField(label: 'Message', controller: controller));
      await tester.tap(find.byType(TpTextField));
      await tester.pumpAndSettle();

      await _shortcut(tester, LogicalKeyboardKey.keyA);
      expect(controller.selection,
          TextSelection(baseOffset: 0, extentOffset: controller.text.length));

      await _shortcut(tester, LogicalKeyboardKey.keyC);
      expect(clipboard.text, 'Grüße aus Köln 🍺');

      await _shortcut(tester, LogicalKeyboardKey.keyX);
      expect(controller.text, isEmpty);
      expect(clipboard.text, 'Grüße aus Köln 🍺');

      await _shortcut(tester, LogicalKeyboardKey.keyV);
      await _shortcut(tester, LogicalKeyboardKey.keyV);
      expect(controller.text, 'Grüße aus Köln 🍺Grüße aus Köln 🍺');
    }, variant: _desktop);

    testWidgets('right click lists edit actions and enables what applies',
        (tester) async {
      final MockClipboard clipboard =
          MockClipboard(tester, text: 'relay.telepathy.chat');
      addTearDown(clipboard.dispose);
      final TextEditingController controller =
          TextEditingController(text: 'alice');
      addTearDown(controller.dispose);
      await _pump(
          tester, TpTextField(label: 'Peer ID', controller: controller));

      await _rightClick(tester, tester.getCenter(find.byType(EditableText)));
      expect(_menuRows(tester), <String, bool>{
        'Cut': false,
        'Copy': false,
        'Paste': true,
        'Select all': true,
      });
      // Desktop menus stack rows vertically at the pointer.
      final Rect copy = tester.getRect(find.text('Copy'));
      final Rect paste = tester.getRect(find.text('Paste'));
      expect(paste.top, greaterThan(copy.bottom));

      await tester.tap(find.text('Select all'));
      await tester.pumpAndSettle();
      expect(find.byType(TpTextSelectionToolbar), findsNothing);
      expect(controller.selection.textInside(controller.text), 'alice');

      await _rightClick(tester, tester.getCenter(find.byType(EditableText)));
      expect(_menuRows(tester)['Copy'], isTrue);
      expect(_menuRows(tester)['Cut'], isTrue);
      await tester.tap(find.text('Cut'));
      await tester.pumpAndSettle();
      expect(clipboard.text, 'alice');
      expect(controller.text, isEmpty);

      // Disabled rows do nothing.
      await _rightClick(tester, tester.getCenter(find.byType(EditableText)));
      expect(_menuRows(tester)['Select all'], isFalse,
          reason: 'nothing to select in an empty field');
      await tester.tap(find.text('Copy'));
      await tester.pumpAndSettle();
      expect(find.byType(TpTextSelectionToolbar), findsOneWidget);
      expect(clipboard.text, 'alice');
    }, variant: _desktop);

    testWidgets('paste is disabled while the clipboard is empty',
        (tester) async {
      final MockClipboard clipboard = MockClipboard(tester);
      addTearDown(clipboard.dispose);
      await _pump(
          tester,
          TpTextField(
              label: 'Peer ID', controller: TextEditingController(text: 'x')));
      await _rightClick(tester, tester.getCenter(find.byType(EditableText)));
      expect(_menuRows(tester)['Paste'], isFalse);
    }, variant: _desktop);

    testWidgets('desktop draws no touch handles', (tester) async {
      expect(tpTextSelectionControls.getHandleSize(20), Size.zero);
    }, variant: _desktop);
  });

  group('touch selection', () {
    testWidgets('long press selects a word with handles and a toolbar',
        (tester) async {
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          const MethodChannel('telepathy/clipboard'), (call) async => false);
      final MockClipboard clipboard = MockClipboard(tester, text: 'x');
      addTearDown(clipboard.dispose);
      final TextEditingController controller =
          TextEditingController(text: 'meet at Café Ünter');
      addTearDown(controller.dispose);
      await pumpInShell(
        tester,
        Padding(
          padding: const EdgeInsets.fromLTRB(24, 120, 24, 24),
          child: Align(
            alignment: Alignment.topLeft,
            child: SizedBox(
                width: 320,
                child: TpTextField(label: 'Note', controller: controller)),
          ),
        ),
        size: const Size(400, 400),
      );
      await tester.pumpAndSettle();

      final Offset origin = tester.getTopLeft(find.byType(EditableText));
      final RenderEditable render = _editable(tester).renderEditable;
      // Press in the middle of "Café".
      final Rect caret =
          render.getLocalRectForCaret(const TextPosition(offset: 10));
      await tester.longPressAt(render.localToGlobal(caret.center));
      await tester.pumpAndSettle();

      expect(controller.selection.textInside(controller.text), 'Café');
      final EditableTextState state = _editable(tester);
      expect(state.selectionOverlay!.handlesAreVisible, isTrue);
      expect(tpTextSelectionControls.getHandleSize(20), const Size(22, 22));
      expect(find.byType(TpTextSelectionToolbar), findsOneWidget);

      // The touch toolbar is one horizontal row above the selection.
      final Rect copy = tester.getRect(find.text('Copy'));
      final Rect cut = tester.getRect(find.text('Cut'));
      expect(copy.top, moreOrLessEquals(cut.top));
      expect(copy.bottom, lessThan(origin.dy));

      await tester.tap(find.text('Copy'));
      await tester.pumpAndSettle();
      expect(clipboard.text, 'Café');
      expect(find.text('Text copied'), findsOneWidget);
    }, variant: TargetPlatformVariant.only(TargetPlatform.android));

    testWidgets('iOS uses the system context menu where supported',
        (tester) async {
      final List<MethodCall> calls = <MethodCall>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          SystemChannels.platform, (MethodCall call) async {
        calls.add(call);
        return null;
      });
      addTearDown(() => tester.binding.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.platform, null));
      // The app inherits the platform's MediaQuery; this one reports an iOS
      // version with the native edit menu.
      await tester.pumpWidget(MediaQuery(
        data: MediaQueryData.fromView(tester.view)
            .copyWith(supportsShowingSystemContextMenu: true),
        child: buildInShell(
          Center(
            child: SizedBox(
              width: 300,
              child: TpTextField(
                  label: 'Note',
                  controller: TextEditingController(text: 'hello there')),
            ),
          ),
        ),
      ));
      await tester.pumpAndSettle();
      await tester.tap(find.byType(TpTextField));
      await tester.pumpAndSettle();

      final field = _editable(tester);
      field.widget.controller.selection =
          const TextSelection(baseOffset: 0, extentOffset: 5);
      await tester.pumpAndSettle();
      field.showToolbar();
      await tester.pumpAndSettle();

      expect(find.byType(SystemContextMenu), findsOneWidget);
      expect(find.byType(TpTextSelectionToolbar), findsNothing);
      expect(calls.map((MethodCall c) => c.method),
          contains('ContextMenu.showSystemContextMenu'));
      final menu =
          tester.widget<SystemContextMenu>(find.byType(SystemContextMenu));
      final copy =
          menu.items.whereType<IOSSystemContextMenuItemCustom>().single;
      expect(copy.title, 'Copy');
      expect(menu.items.whereType<IOSSystemContextMenuItemCopy>(), isEmpty);
      await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
        SystemChannels.platform.name,
        SystemChannels.platform.codec.encodeMethodCall(MethodCall(
            'ContextMenu.onPerformCustomAction',
            [0, copy.hashCode.toString()])),
        (_) {},
      );
      await tester.pumpAndSettle();
      final write =
          calls.singleWhere((call) => call.method == 'Clipboard.setData');
      expect(write.arguments, {'text': 'hello'});
      expect(find.text('Text copied'), findsOneWidget);
    }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));
  });
}
