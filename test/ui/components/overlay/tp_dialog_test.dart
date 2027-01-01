import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/app_shell_harness.dart';
import '../../support.dart';

/// Opens a dialog from a button and records the popped result.
class _Opener extends StatefulWidget {
  const _Opener({
    required this.builder,
    this.barrierDismissible = true,
    this.openerFocusNode,
  });

  final WidgetBuilder builder;
  final bool barrierDismissible;
  final FocusNode? openerFocusNode;

  @override
  State<_Opener> createState() => _OpenerState();
}

class _OpenerState extends State<_Opener> {
  Object? result = 'never closed';

  @override
  Widget build(BuildContext context) {
    return Center(
      child: TpPressable(
        focusNode: widget.openerFocusNode,
        onPressed: () async {
          final Object? value = await showTpDialog<Object>(
            context: context,
            barrierDismissible: widget.barrierDismissible,
            builder: widget.builder,
          );
          setState(() => result = value);
        },
        child: const Padding(
          padding: EdgeInsets.all(12),
          child: Text('Remove contact'),
        ),
      ),
    );
  }
}

Widget _confirmDialog(BuildContext context) {
  return TpDialog(
    title: const Text('Remove Ada Lovelace?'),
    content: const Text(
        'You will stop seeing Ada Lovelace’s presence and won’t be able to call her until you add her again.'),
    actions: <Widget>[
      TpPressable(
        onPressed: () => Navigator.of(context).pop('cancel'),
        child: const Padding(padding: EdgeInsets.all(8), child: Text('Cancel')),
      ),
      TpPressable(
        onPressed: () => Navigator.of(context).pop('remove'),
        child: const Padding(padding: EdgeInsets.all(8), child: Text('Remove')),
      ),
    ],
  );
}

_OpenerState _opener(WidgetTester tester) =>
    tester.state<_OpenerState>(find.byType(_Opener));

void main() {
  setUpAll(loadNunito);

  testWidgets('returns the value the dialog is popped with',
      (WidgetTester tester) async {
    await tester
        .pumpWidget(tpTestApp(home: const _Opener(builder: _confirmDialog)));
    await tester.tap(find.text('Remove contact'));
    await tester.pumpAndSettle();

    expect(find.text('Remove Ada Lovelace?'), findsOneWidget);
    await tester.tap(find.text('Remove'));
    await tester.pumpAndSettle();

    expect(find.text('Remove Ada Lovelace?'), findsNothing);
    expect(_opener(tester).result, 'remove');
  });

  testWidgets('barrier tap and Esc dismiss with null when dismissible',
      (WidgetTester tester) async {
    await tester
        .pumpWidget(tpTestApp(home: const _Opener(builder: _confirmDialog)));

    await tester.tap(find.text('Remove contact'));
    await tester.pumpAndSettle();
    await tester.tapAt(const Offset(5, 5));
    await tester.pumpAndSettle();
    expect(find.text('Remove Ada Lovelace?'), findsNothing);
    expect(_opener(tester).result, isNull);

    await tester.tap(find.text('Remove contact'));
    await tester.pumpAndSettle();
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(find.text('Remove Ada Lovelace?'), findsNothing);
    expect(_opener(tester).result, isNull);
  });

  testWidgets('barrier tap and Esc do nothing when not dismissible',
      (WidgetTester tester) async {
    await tester.pumpWidget(tpTestApp(
        home:
            const _Opener(builder: _confirmDialog, barrierDismissible: false)));
    await tester.tap(find.text('Remove contact'));
    await tester.pumpAndSettle();

    await tester.tapAt(const Offset(5, 5));
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    expect(find.text('Remove Ada Lovelace?'), findsOneWidget);
    expect(_opener(tester).result, 'never closed');
  });

  testWidgets('Tab stays inside the dialog and focus returns to the opener',
      (WidgetTester tester) async {
    final FocusNode opener = FocusNode(debugLabel: 'opener');
    addTearDown(opener.dispose);
    final FocusNode cancel = FocusNode(debugLabel: 'cancel');
    final FocusNode remove = FocusNode(debugLabel: 'remove');
    addTearDown(cancel.dispose);
    addTearDown(remove.dispose);

    await tester.pumpWidget(tpTestApp(
      home: _Opener(
        openerFocusNode: opener,
        builder: (BuildContext context) => TpDialog(
          title: const Text('Leave room?'),
          actions: <Widget>[
            TpPressable(
              focusNode: cancel,
              onPressed: () => Navigator.of(context).pop(),
              child: const Text('Stay'),
            ),
            TpPressable(
              focusNode: remove,
              onPressed: () => Navigator.of(context).pop(),
              child: const Text('Leave'),
            ),
          ],
        ),
      ),
    ));

    opener.requestFocus();
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(find.text('Leave room?'), findsOneWidget);

    final Set<FocusNode> visited = <FocusNode>{};
    for (int i = 0; i < 6; i++) {
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pump();
      final FocusNode? focused = FocusManager.instance.primaryFocus;
      expect(focused, isNot(same(opener)),
          reason: 'focus escaped the dialog on Tab #$i');
      if (focused == cancel || focused == remove) visited.add(focused!);
    }
    expect(visited, <FocusNode>{cancel, remove});

    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(find.text('Leave room?'), findsNothing);
    expect(opener.hasPrimaryFocus, isTrue);
  });

  testWidgets('captures a nested theme when opened through a navigator key',
      (WidgetTester tester) async {
    final GlobalKey<NavigatorState> navigatorKey = GlobalKey<NavigatorState>();
    const Color nestedAccent = Color(0xFF0E9F6E);
    Color? seenAccent;

    await tester.pumpWidget(tpTestApp(
      navigatorKey: navigatorKey,
      home: TelepathyTheme(
        data: TpThemeData.dark(accent: nestedAccent),
        child: Builder(
          builder: (BuildContext nestedContext) => Center(
            child: TpPressable(
              onPressed: () {
                final NavigatorState navigator = navigatorKey.currentState!;
                navigator.push(TpDialogRoute<void>(
                  context: nestedContext,
                  themes: InheritedTheme.capture(
                      from: nestedContext, to: navigator.context),
                  builder: (BuildContext dialogContext) {
                    seenAccent = dialogContext.tp.colors.accent;
                    return const TpDialog(title: Text('Incoming call'));
                  },
                ));
              },
              child: const Text('Ring'),
            ),
          ),
        ),
      ),
    ));

    await tester.tap(find.text('Ring'));
    await tester.pumpAndSettle();
    expect(find.text('Incoming call'), findsOneWidget);
    expect(seenAccent, nestedAccent);
  });

  testWidgets('its title is a heading for a screen reader',
      (WidgetTester tester) async {
    await tester
        .pumpWidget(tpTestApp(home: const _Opener(builder: _confirmDialog)));
    await tester.tap(find.text('Remove contact'));
    await tester.pumpAndSettle();

    expect(tester.getSemantics(find.text('Remove Ada Lovelace?')),
        isSemantics(label: 'Remove Ada Lovelace?', isHeader: true));
  });

  testWidgets('names the route for assistive technology',
      (WidgetTester tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    await tester
        .pumpWidget(tpTestApp(home: const _Opener(builder: _confirmDialog)));
    await tester.tap(find.text('Remove contact'));
    await tester.pumpAndSettle();

    expect(
      tester.getSemantics(find.byType(TpDialog)),
      matchesSemantics(
        label: 'Remove Ada Lovelace?',
        scopesRoute: true,
        namesRoute: true,
      ),
    );
    semantics.dispose();
  });

  testWidgets('sizes to content within 280 to 560 px, or to a fixed width',
      (WidgetTester tester) async {
    await tester.binding.setSurfaceSize(const Size(1280, 800));
    addTearDown(() => tester.binding.setSurfaceSize(null));

    await tester.pumpWidget(tpTestApp(
      home: _Opener(builder: (_) => const TpDialog(title: Text('Hi'))),
    ));
    await tester.tap(find.text('Remove contact'));
    await tester.pumpAndSettle();
    final Finder surface = find
        .descendant(
            of: find.byType(TpDialog), matching: find.byType(DecoratedBox))
        .first;
    expect(tester.getSize(surface).width, 280);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    final String longLine = List<String>.filled(40, 'Grace Hopper').join(' ');
    _opener(tester);
    await tester.pumpWidget(tpTestApp(
      home: _Opener(builder: (_) => TpDialog(content: Text(longLine))),
    ));
    await tester.tap(find.text('Remove contact'));
    await tester.pumpAndSettle();
    expect(
      tester
          .getSize(find
              .descendant(
                  of: find.byType(TpDialog),
                  matching: find.byType(DecoratedBox))
              .first)
          .width,
      560,
    );
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    await tester.pumpWidget(tpTestApp(
      home: _Opener(
          builder: (_) => const TpDialog(width: 420, title: Text('Add room'))),
    ));
    await tester.tap(find.text('Remove contact'));
    await tester.pumpAndSettle();
    expect(
      tester
          .getSize(find
              .descendant(
                  of: find.byType(TpDialog),
                  matching: find.byType(DecoratedBox))
              .first)
          .width,
      420,
    );
  });

  testWidgets('tall content scrolls and the actions stay on screen',
      (WidgetTester tester) async {
    await tester.binding.setSurfaceSize(const Size(800, 400));
    addTearDown(() => tester.binding.setSurfaceSize(null));

    await tester.pumpWidget(tpTestApp(
      home: _Opener(
        builder: (BuildContext context) => TpDialog(
          title: const Text('Release notes'),
          content: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              for (int i = 1; i <= 60; i++)
                Text('Change $i: improved relay fallback'),
            ],
          ),
          actions: <Widget>[
            TpPressable(
              onPressed: () => Navigator.of(context).pop('ok'),
              child: const Text('Close'),
            ),
          ],
        ),
      ),
    ));
    await tester.tap(find.text('Remove contact'));
    await tester.pumpAndSettle();

    final Rect close = tester.getRect(find.text('Close'));
    expect(close.bottom, lessThanOrEqualTo(400));
    expect(find.text('Change 60: improved relay fallback').hitTestable(),
        findsNothing);

    await tester.scrollUntilVisible(
        find.text('Change 60: improved relay fallback'), 200,
        scrollable: find.byType(Scrollable).last);
    expect(find.text('Change 60: improved relay fallback').hitTestable(),
        findsOneWidget);
    await tester.tap(find.text('Close'));
    await tester.pumpAndSettle();
    expect(_opener(tester).result, 'ok');
  });

  testWidgets('the keyboard leaves the actions visible and the form scrollable',
      (WidgetTester tester) async {
    await pumpInShell(tester, const Text('Rooms'), size: const Size(400, 800));
    unawaited(showTpDialog<void>(
      context: tester.element(find.text('Rooms')),
      builder: (BuildContext context) => TpDialog(
        title: const Text('Add Room'),
        width: 340,
        content: const Column(
          children: <Widget>[
            TpTextField(label: 'Room name'),
            TpTextField(label: 'Room description', minLines: 14, maxLines: 14),
            Text('Only invited contacts can join.'),
          ],
        ),
        actions: <Widget>[
          TpButton(label: 'Create Room', onPressed: Navigator.of(context).pop),
        ],
      ),
    ));
    await tester.pumpAndSettle();

    final Finder action = find.widgetWithText(TpButton, 'Create Room');
    final Finder note = find.text('Only invited contacts can join.');
    final Finder roomName = find.byType(EditableText).first;
    final Rect originalAction = tester.getRect(action);
    expect(note.hitTestable(), findsOneWidget);

    await tester.tap(roomName);
    tester.view.viewInsets = const FakeViewPadding(bottom: 300);
    await tester.pumpAndSettle();
    expect(tester.getRect(action).bottom, lessThanOrEqualTo(500));
    expect(
        tester.getTopLeft(find.text('Add Room')).dy, greaterThanOrEqualTo(0));
    expect(MediaQuery.viewInsetsOf(tester.element(roomName)), EdgeInsets.zero);
    expect(note.hitTestable(), findsNothing);
    await tester.ensureVisible(note);
    await tester.pumpAndSettle();
    expect(note.hitTestable(), findsOneWidget);
    expect(action.hitTestable(), findsOneWidget);

    tester.view.resetViewInsets();
    await tester.pumpAndSettle();
    expect(tester.getRect(action), originalAction);
  });

  group('in a window as low as a phone in landscape', () {
    Future<void> open(WidgetTester tester, Size window) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = window;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(tpTestApp(
        home: _Opener(
          builder: (BuildContext context) => TpDialog(
            title: const Text('Rename Room'),
            content: const _Counter(),
            actions: <Widget>[
              TpButton(
                  label: 'Save',
                  onPressed: () => Navigator.of(context).pop('saved')),
            ],
          ),
        ),
      ));
      await tester.tap(find.text('Remove contact'));
      await tester.pumpAndSettle();
    }

    testWidgets('the actions can be reached above the keyboard',
        (WidgetTester tester) async {
      await open(tester, const Size(844, 390));
      tester.view.viewInsets = const FakeViewPadding(bottom: 270);
      await tester.pumpAndSettle();

      await tester.ensureVisible(find.text('Save'));
      await tester.pumpAndSettle();
      expect(tester.getRect(find.text('Save')).bottom, lessThan(390 - 270));
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
      expect(_opener(tester).result, 'saved');
    });

    testWidgets('turning the phone keeps what the content holds',
        (WidgetTester tester) async {
      await open(tester, const Size(390, 844));
      await tester.tap(find.text('0'));
      await tester.pump();

      tester.view.physicalSize = const Size(844, 390);
      await tester.pumpAndSettle();

      expect(find.text('1'), findsOneWidget);
    });
  });
}

/// Counts the presses on it.
class _Counter extends StatefulWidget {
  const _Counter();

  @override
  State<_Counter> createState() => _CounterState();
}

class _CounterState extends State<_Counter> {
  int _presses = 0;

  @override
  Widget build(BuildContext context) => TpPressable(
      onPressed: () => setState(() => _presses++), child: Text('$_presses'));
}
