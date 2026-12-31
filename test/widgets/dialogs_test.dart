import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/dialogs.dart';

import '../support/test_page.dart';

void main() {
  testWidgets('error dialog shows its message and closes from Close or Esc',
      (WidgetTester tester) async {
    final context = await pumpHomeContext(tester);

    showErrorDialog(context, 'Message Send Failed',
        'Zoë is offline — the message to «Łukasz» could not be delivered.');
    await tester.pumpAndSettle();
    expect(find.byType(TpDialog), findsOneWidget);
    expect(find.text('Message Send Failed'), findsOneWidget);
    expect(
        find.text(
            'Zoë is offline — the message to «Łukasz» could not be delivered.'),
        findsOneWidget);

    await tester.tap(find.widgetWithText(TpButton, 'Close'));
    await tester.pumpAndSettle();
    expect(find.text('Message Send Failed'), findsNothing);

    showErrorDialog(context, 'Screenshare Unavailable',
        'Install FFmpeg to share your screen.');
    await tester.pumpAndSettle();
    expect(find.text('Screenshare Unavailable'), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(find.text('Screenshare Unavailable'), findsNothing);
    expect(find.text('Telepathy home'), findsOneWidget);
  });

  testWidgets('unsaved-changes confirmation reports which action was chosen',
      (WidgetTester tester) async {
    final context = await pumpHomeContext(tester);

    Future<bool> choose(Future<void> Function() action) async {
      final answer = unsavedConfirmation(context);
      await tester.pumpAndSettle();
      expect(find.text('Unsaved Changes'), findsOneWidget);
      await action();
      await tester.pumpAndSettle();
      expect(find.text('Unsaved Changes'), findsNothing);
      return answer;
    }

    expect(
        await choose(() => tester.tap(find.widgetWithText(TpButton, 'Leave'))),
        isTrue);
    expect(
        await choose(() => tester.tap(find.widgetWithText(TpButton, 'Cancel'))),
        isFalse);
    // Dismissing without choosing must keep the unsaved changes.
    expect(
        await choose(
            () => tester.sendKeyEvent(LogicalKeyboardKey.escape).then((_) {})),
        isFalse);
    expect(await choose(() => tester.tapAt(const Offset(4, 4))), isFalse);
  });

  testWidgets('a backend error is shown, unless the page that asked is gone',
      (WidgetTester tester) async {
    final context = await pumpHomeContext(tester);
    Future<void> refused() async =>
        throw const DartError(message: 'Łukasz cannot be reached');

    await reportBackendError(context, 'Session failed', refused);
    await tester.pumpAndSettle();
    expect(find.text('Session failed'), findsOneWidget);
    expect(find.text('Łukasz cannot be reached'), findsOneWidget);
    await tester.tap(find.widgetWithText(TpButton, 'Close'));
    await tester.pumpAndSettle();

    int calls = 0;
    await reportBackendError(context, 'Session failed', () async => calls++);
    await tester.pumpAndSettle();
    expect(calls, 1);
    expect(find.text('Session failed'), findsNothing,
        reason: 'a call that worked shows nothing');

    final answer = Completer<void>();
    final Future<void> late =
        reportBackendError(context, 'Session failed', () => answer.future);
    await tester.pumpWidget(const SizedBox.shrink());
    answer.completeError(const DartError(message: 'Łukasz cannot be reached'));
    await late;
    await tester.pumpAndSettle();
    expect(find.text('Session failed'), findsNothing);
    expect(tester.takeException(), isNull);
  });
}
