import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/utils/dialog_utils.dart';
import 'package:telepathy/core/utils/update_checker.dart';

import '../../support/app_shell_harness.dart';
import '../../support/fake_contact.dart';
import '../../support/test_page.dart';

void main() {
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
      AvailableUpdate(
        version: '0.9.4',
        releaseUrl: Uri.parse(
            'https://github.com/chanderlud/telepathy/releases/tag/v0.9.4'),
      ),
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
}
