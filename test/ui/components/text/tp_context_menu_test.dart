import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/components/tp_context_menu.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/app_shell_harness.dart';
import '../../../widgets/home/support/layout_harness.dart';

const Size _screen = Size(600, 500);

/// The attachment menu's rows: an enabled pair, a disabled row, a divider,
/// and a destructive row. [log] records which rows ran.
List<Widget> _attachmentRows(List<String> log, {VoidCallback? onCopy}) =>
    <Widget>[
      const TpMenuItem(label: 'Open with…'),
      TpMenuItem(label: 'Copy', onPressed: onCopy ?? () => log.add('copy')),
      TpMenuItem(label: 'Copy link', onPressed: () => log.add('copy link')),
      TpMenuItem(
          label: 'View in Folder', onPressed: () => log.add('view in folder')),
      const TpMenuDivider(),
      TpMenuItem(
          label: 'Delete',
          destructive: true,
          onPressed: () => log.add('delete')),
    ];

/// A surface that opens the attachment menu where it is right-clicked.
Widget _rightClickSurface(List<String> log,
    {List<Future<void>>? opened, VoidCallback? onCopy}) {
  return Builder(builder: (BuildContext context) {
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onSecondaryTapUp: (TapUpDetails details) {
        final Future<void> closed = showTpContextMenu(
          context: context,
          globalPosition: details.globalPosition,
          menuChildren: _attachmentRows(log, onCopy: onCopy),
        );
        opened?.add(closed);
      },
      child: const SizedBox.expand(),
    );
  });
}

Future<void> _rightClick(WidgetTester tester, Offset position) async {
  await tester.tapAt(position,
      buttons: kSecondaryButton, kind: PointerDeviceKind.mouse);
  await tester.pumpAndSettle();
}

bool _hasFocus(WidgetTester tester, String label) =>
    Focus.of(tester.element(find.text(label))).hasPrimaryFocus;

Future<void> _key(WidgetTester tester, LogicalKeyboardKey key) async {
  await tester.sendKeyEvent(key);
  await tester.pumpAndSettle();
}

Rect _menuRect(WidgetTester tester) => tester.getRect(find.byType(TpMenuPanel));

void main() {
  setUpAll(Harness.loadAppFont);

  group('at a pointer position', () {
    testWidgets('opens at the click and runs the chosen row', (tester) async {
      final List<String> log = <String>[];
      final List<Future<void>> opened = <Future<void>>[];
      await pumpInShell(tester, _rightClickSurface(log, opened: opened),
          size: _screen);

      await _rightClick(tester, const Offset(120, 80));
      expect(find.byType(TpMenuPanel), findsOneWidget);
      expect(_menuRect(tester).topLeft, const Offset(120, 80));

      bool closed = false;
      opened.single.then((_) => closed = true);
      await tester.tap(find.text('View in Folder'));
      await tester.pumpAndSettle();

      expect(log, <String>['view in folder']);
      expect(find.byType(TpMenuPanel), findsNothing);
      expect(closed, isTrue);
    });

    testWidgets('flips to stay on screen near the bottom-right corner',
        (tester) async {
      await pumpInShell(tester, _rightClickSurface(<String>[]), size: _screen);

      await _rightClick(tester, const Offset(590, 490));
      final Rect menu = _menuRect(tester);
      expect(menu.right, lessThanOrEqualTo(_screen.width - 8));
      expect(menu.bottom, lessThanOrEqualTo(_screen.height - 8));
      expect(menu.bottomRight, const Offset(590, 490),
          reason: 'the menu grows up and to the left from the pointer');
    });

    testWidgets('Esc and outside clicks close without running a row',
        (tester) async {
      final List<String> log = <String>[];
      await pumpInShell(tester, _rightClickSurface(log), size: _screen);

      await _rightClick(tester, const Offset(100, 100));
      await _key(tester, LogicalKeyboardKey.escape);
      expect(find.byType(TpMenuPanel), findsNothing);

      await _rightClick(tester, const Offset(100, 100));
      await tester.tapAt(const Offset(500, 400));
      await tester.pumpAndSettle();
      expect(find.byType(TpMenuPanel), findsNothing);
      expect(log, isEmpty);
    });

    testWidgets('disabled rows ignore taps and keep the menu open',
        (tester) async {
      final List<String> log = <String>[];
      await pumpInShell(tester, _rightClickSurface(log), size: _screen);
      await _rightClick(tester, const Offset(100, 100));

      await tester.tap(find.text('Open with…'));
      await tester.pumpAndSettle();
      expect(find.byType(TpMenuPanel), findsOneWidget);
      expect(log, isEmpty);
    });

    testWidgets('a throwing row still closes the menu', (tester) async {
      await pumpInShell(
        tester,
        _rightClickSurface(<String>[],
            onCopy: () => throw StateError('clipboard unavailable')),
        size: _screen,
      );
      await _rightClick(tester, const Offset(100, 100));

      await tester.tap(find.text('Copy'));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isA<StateError>());
      expect(find.byType(TpMenuPanel), findsNothing);
    });

    testWidgets('destructive rows use the danger text color', (tester) async {
      await pumpInShell(tester, _rightClickSurface(<String>[]), size: _screen);
      await _rightClick(tester, const Offset(100, 100));
      final TpColors colors = TpThemeData.dark().colors;
      expect(tester.widget<Text>(find.text('Delete')).style!.color,
          colors.dangerText);
      expect(tester.widget<Text>(find.text('Open with…')).style!.color,
          colors.textDisabled);
    });

    testWidgets('a pointer-opened menu focuses no row until a key is pressed',
        (tester) async {
      await pumpInShell(tester, _rightClickSurface(<String>[]), size: _screen);
      await _rightClick(tester, const Offset(100, 100));
      for (final String label in <String>['Copy', 'Copy link', 'Delete']) {
        expect(_hasFocus(tester, label), isFalse, reason: label);
      }
      await _key(tester, LogicalKeyboardKey.arrowDown);
      expect(_hasFocus(tester, 'Copy'), isTrue);
    });
  });

  group('from the keyboard', () {
    late List<String> log;
    late FocusNode trigger;

    Future<void> pumpAnchored(WidgetTester tester) async {
      log = <String>[];
      trigger = FocusNode();
      addTearDown(trigger.dispose);
      await pumpInShell(
        tester,
        Align(
          alignment: Alignment.topLeft,
          child: Padding(
            padding: const EdgeInsets.all(40),
            child: TpContextMenu(
              menuChildren: _attachmentRows(log),
              builder: (BuildContext context, MenuController controller, _) {
                return TpPressable(
                  focusNode: trigger,
                  autofocus: true,
                  onPressed: controller.open,
                  child: const Padding(
                    padding: EdgeInsets.all(8),
                    child: Text('Attachment options'),
                  ),
                );
              },
            ),
          ),
        ),
        size: _screen,
      );
      await tester.pumpAndSettle();
      expect(trigger.hasFocus, isTrue);
    }

    testWidgets('Enter opens below the anchor with the first enabled row',
        (tester) async {
      await pumpAnchored(tester);
      await _key(tester, LogicalKeyboardKey.enter);

      expect(_menuRect(tester).top,
          tester.getRect(find.text('Attachment options')).bottom + 8 + 4);
      expect(_hasFocus(tester, 'Copy'), isTrue,
          reason: 'the disabled first row is skipped');
    });

    testWidgets('arrows skip disabled rows and wrap; Home and End jump',
        (tester) async {
      await pumpAnchored(tester);
      await _key(tester, LogicalKeyboardKey.enter);

      await _key(tester, LogicalKeyboardKey.arrowDown);
      expect(_hasFocus(tester, 'Copy link'), isTrue);
      await _key(tester, LogicalKeyboardKey.end);
      expect(_hasFocus(tester, 'Delete'), isTrue);
      await _key(tester, LogicalKeyboardKey.arrowDown);
      expect(_hasFocus(tester, 'Copy'), isTrue, reason: 'wraps to the top');
      await _key(tester, LogicalKeyboardKey.arrowUp);
      expect(_hasFocus(tester, 'Delete'), isTrue, reason: 'wraps to the end');
      await _key(tester, LogicalKeyboardKey.home);
      expect(_hasFocus(tester, 'Copy'), isTrue);
    });

    testWidgets('Enter runs the focused row and returns focus to the anchor',
        (tester) async {
      await pumpAnchored(tester);
      await _key(tester, LogicalKeyboardKey.enter);
      await _key(tester, LogicalKeyboardKey.arrowDown);
      await _key(tester, LogicalKeyboardKey.arrowDown);
      await _key(tester, LogicalKeyboardKey.enter);

      expect(log, <String>['view in folder']);
      expect(find.byType(TpMenuPanel), findsNothing);
      expect(trigger.hasPrimaryFocus, isTrue);
    });

    testWidgets('Esc closes and returns focus to the anchor', (tester) async {
      await pumpAnchored(tester);
      await _key(tester, LogicalKeyboardKey.enter);
      await _key(tester, LogicalKeyboardKey.escape);

      expect(find.byType(TpMenuPanel), findsNothing);
      expect(trigger.hasPrimaryFocus, isTrue);
      expect(log, isEmpty);
    });

    testWidgets('typing jumps to matching rows and cycles on repeats',
        (tester) async {
      await pumpAnchored(tester);
      await _key(tester, LogicalKeyboardKey.enter);

      await _key(tester, LogicalKeyboardKey.keyV);
      expect(_hasFocus(tester, 'View in Folder'), isTrue);
      await tester.pump(const Duration(seconds: 1));

      await _key(tester, LogicalKeyboardKey.keyC);
      expect(_hasFocus(tester, 'Copy'), isTrue);
      await _key(tester, LogicalKeyboardKey.keyC);
      expect(_hasFocus(tester, 'Copy link'), isTrue,
          reason: 'the same letter again moves to the next match');
      await tester.pump(const Duration(seconds: 1));

      // Nothing starts with "o" among the enabled rows ("Open with…" is
      // disabled), so focus stays put.
      await _key(tester, LogicalKeyboardKey.keyO);
      expect(_hasFocus(tester, 'Copy link'), isTrue);
      await tester.pump(const Duration(seconds: 1));
    });
  });
}
