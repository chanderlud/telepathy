import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/calls/accept_call_prompt.dart';
import 'package:telepathy/core/updates/update_dialog.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support/app_shell_harness.dart';
import '../../support/fake_contact.dart';
import '../../support/test_page.dart';

void main() {
  testWidgets(
      'incoming-call prompt answers with its buttons and ignores Esc and the '
      'barrier', (WidgetTester tester) async {
    final context = await pumpHomeContext(tester);
    final caller =
        FakeContact(id: 'incoming-peer-ines', contactNickname: 'Inês Álvarez');

    final accepted =
        acceptCallPrompt(context, caller, Completer<void>().future);
    await tester.pumpAndSettle();
    expect(find.text('Accept call from Inês Álvarez?'), findsOneWidget);

    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.tapAt(const Offset(4, 4));
    await tester.pumpAndSettle();
    expect(find.text('Accept call from Inês Álvarez?'), findsOneWidget,
        reason: 'only an explicit answer or the timeout may close the prompt');

    await tester.tap(find.widgetWithText(TpButton, 'Accept'));
    await tester.pumpAndSettle();
    expect(await accepted, isTrue);
    expect(find.text('Accept call from Inês Álvarez?'), findsNothing);

    final denied = acceptCallPrompt(context, caller, Completer<void>().future);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TpButton, 'Deny'));
    await tester.pumpAndSettle();
    expect(await denied, isFalse);

    final ignored = acceptCallPrompt(context, caller, Completer<void>().future);
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 10));
    await tester.pumpAndSettle();
    expect(await ignored, isFalse, reason: 'an unanswered prompt times out');
    expect(find.text('Accept call from Inês Álvarez?'), findsNothing);
  });

  testWidgets('a call from a contact with a very long name can be answered',
      (WidgetTester tester) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(360, 640);
    addTearDown(tester.view.reset);
    final BuildContext context = await pumpHomeContext(tester);

    final Future<bool> answer = acceptCallPrompt(
      context,
      FakeContact(id: 'long', contactNickname: 'Inês Álvarez ' * 60),
      Completer<void>().future,
    );
    await tester.pumpAndSettle();

    final Finder accept = find.widgetWithText(TpButton, 'Accept');
    expect(tester.getRect(accept).bottom, lessThan(640));
    await tester.tap(accept);
    await tester.pumpAndSettle();
    expect(await answer, isTrue);
  });

  testWidgets(
      'incoming-call prompt keeps the theme of the context that opened it',
      (WidgetTester tester) async {
    const Color teal = Color(0xFF14B8A6);
    final callerKey = GlobalKey();
    await pumpInShell(
      tester,
      TestPage(
        child: TelepathyTheme(
          data: TpThemeData.dark(accent: teal),
          child: SizedBox(key: callerKey),
        ),
      ),
    );

    final answer = acceptCallPrompt(
      callerKey.currentContext!,
      FakeContact(id: 'incoming-peer-theme', contactNickname: 'Mateo Silva'),
      Completer<void>().future,
    );
    await tester.pumpAndSettle();

    // The route lives on the root navigator, above the nested theme; only
    // the captured theme can give the button the caller's accent.
    expect(_buttonFill(tester, 'Accept'), teal);

    await tester.tap(find.widgetWithText(TpButton, 'Deny'));
    await tester.pumpAndSettle();
    expect(await answer, isFalse);
  });

  testWidgets(
      'backend cancellation cannot let an incoming-call timeout pop the original scaffold',
      (WidgetTester tester) async {
    final navigatorKey = GlobalKey<NavigatorState>();
    const homeKey = ValueKey<String>('incoming-call-race-home');
    final cancellation = Completer<void>();

    await pumpInShell(
      tester,
      const TestPage(key: homeKey, child: Text('Telepathy home')),
      navigatorKey: navigatorKey,
    );

    final prompt = acceptCallPrompt(
      navigatorKey.currentContext!,
      FakeContact(
        id: 'incoming-call-peer-57',
        contactNickname: 'Nora Garcia',
      ),
      cancellation.future,
    );
    await tester.pump();
    expect(find.text('Accept call from Nora Garcia?'), findsOneWidget);

    cancellation.complete();
    await tester.pump();
    expect(find.text('Accept call from Nora Garcia?'), findsNothing);

    await tester.pump(const Duration(seconds: 10));
    await tester.pumpAndSettle();

    expect(await prompt, isFalse);
    expect(find.byKey(homeKey), findsOneWidget,
        reason: 'the prompt timeout must not pop the original navigator route');
  });

  testWidgets(
      'backend cancellation removes the incoming prompt beneath a newer dialog',
      (WidgetTester tester) async {
    final navigatorKey = GlobalKey<NavigatorState>();
    const homeKey = ValueKey<String>('stacked-dialog-race-home');
    final cancellation = Completer<void>();

    await pumpInShell(
      tester,
      const TestPage(key: homeKey, child: Text('Telepathy home')),
      navigatorKey: navigatorKey,
    );

    final prompt = acceptCallPrompt(
      navigatorKey.currentContext!,
      FakeContact(
        id: 'incoming-call-peer-stacked-57',
        contactNickname: 'Mateo Silva',
      ),
      cancellation.future,
    );
    await tester.pump();

    // An update check finishing while the call prompt is open stacks a
    // newer dialog above it.
    final newerDialog = showUpdateAvailableDialog(
      navigatorKey.currentContext!,
      '0.9.4',
    );
    await tester.pumpAndSettle();
    expect(find.text('Accept call from Mateo Silva?'), findsOneWidget);
    expect(find.text('Update Available'), findsOneWidget);

    cancellation.complete();
    await tester.pumpAndSettle();

    expect(find.text('Accept call from Mateo Silva?'), findsNothing,
        reason: 'cancellation must remove the incoming prompt route itself');
    expect(find.text('Update Available'), findsOneWidget,
        reason: 'cancellation must not dismiss a newer dialog route');
    expect(await prompt, isFalse);

    await tester.tap(find.text('Later'));
    await tester.pumpAndSettle();
    await newerDialog;
    expect(find.byKey(homeKey), findsOneWidget);
  });

  testWidgets(
      'an incoming-call prompt that something else closed is a decline, and '
      'its timeout does nothing more', (WidgetTester tester) async {
    final context = await pumpHomeContext(tester);
    final caller =
        FakeContact(id: 'incoming-peer-ines', contactNickname: 'Inês Álvarez');

    final answer = acceptCallPrompt(context, caller, Completer<void>().future);
    await tester.pumpAndSettle();
    tester.state<NavigatorState>(find.byType(Navigator)).pop();
    await tester.pumpAndSettle();

    expect(await answer, isFalse);
    // Ten seconds on, the timeout would close a route that is already gone.
    await tester.pump(const Duration(seconds: 11));
    expect(tester.takeException(), isNull);
    expect(find.text('Telepathy home'), findsOneWidget);
  });

  testWidgets('an offer that ends after its answer leaves the answer alone',
      (WidgetTester tester) async {
    final context = await pumpHomeContext(tester);
    final caller =
        FakeContact(id: 'incoming-peer-ines', contactNickname: 'Inês Álvarez');
    final ended = Completer<void>();

    final answer = acceptCallPrompt(context, caller, ended.future);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TpButton, 'Accept'));
    await tester.pump();
    // The prompt is still fading out when the offer ends.
    ended.complete();
    await tester.pumpAndSettle();

    expect(await answer, isTrue);
    await tester.pump(const Duration(seconds: 11));
    expect(tester.takeException(), isNull);
  });

  testWidgets('a prompt asked for by a page that is gone is a decline',
      (WidgetTester tester) async {
    final context = await pumpHomeContext(tester);
    final caller =
        FakeContact(id: 'incoming-peer-ines', contactNickname: 'Inês Álvarez');
    await tester.pumpWidget(const SizedBox.shrink());

    expect(await acceptCallPrompt(context, caller, Completer<void>().future),
        isFalse);
  });
}

/// The fill of the [TpButton] labelled [label].
Color? _buttonFill(WidgetTester tester, String label) {
  final decorations = tester
      .widgetList<DecoratedBox>(find.descendant(
        of: find.widgetWithText(TpButton, label),
        matching: find.byType(DecoratedBox),
      ))
      // Foreground boxes are hover and press tints layered over the fill.
      .where((box) => box.position == DecorationPosition.background)
      .map((box) => box.decoration)
      .whereType<BoxDecoration>()
      .where((decoration) => decoration.color != null);
  return decorations.single.color;
}
