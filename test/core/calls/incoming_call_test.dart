import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:telepathy/core/calls/incoming_call.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support/app_shell_harness.dart';
import '../../support/fake_contact.dart';
import '../../support/platform/microphone_permission.dart';
import '../../support/test_page.dart';

void main() {
  late FakeMicrophonePermission microphone;
  late Completer<void> offerEnd;
  late int ringingStopped;

  setUp(() {
    microphone = FakeMicrophonePermission()..install();
    ringingStopped = 0;
  });

  /// Opens the prompt for an incoming call, which the test then answers.
  Future<Future<bool>> ring(WidgetTester tester) async {
    offerEnd = Completer<void>();
    final navigatorKey = GlobalKey<NavigatorState>();
    await pumpInShell(
      tester,
      const TestPage(child: Text('Telepathy home')),
      navigatorKey: navigatorKey,
    );
    final answer = confirmIncomingCall(
      navigatorKey.currentContext!,
      FakeContact(id: 'incoming-peer-ines', contactNickname: 'Inês Álvarez'),
      offerEnd.future,
      stopRinging: () => ringingStopped += 1,
    );
    await tester.pumpAndSettle();
    return answer;
  }

  Future<void> press(WidgetTester tester, String label) async {
    await tester.tap(find.widgetWithText(TpButton, label));
    await tester.pumpAndSettle();
  }

  testWidgets('accepting a call asks for the microphone before answering',
      (WidgetTester tester) async {
    final answer = await ring(tester);
    expect(microphone.requests, 0, reason: 'a ringing call is not joined yet');

    await press(tester, 'Accept');

    expect(await answer, isTrue);
    expect(microphone.requests, 1);
    expect(ringingStopped, 1);
  }, variant: askingPlatforms);

  testWidgets('declining a call never asks for the microphone',
      (WidgetTester tester) async {
    final answer = await ring(tester);
    await press(tester, 'Deny');

    expect(await answer, isFalse);
    expect(microphone.requests, 0);
    expect(ringingStopped, 1);
  }, variant: askingPlatforms);

  testWidgets('a refused microphone declines the call and says why',
      (WidgetTester tester) async {
    microphone.answer = PermissionStatus.permanentlyDenied;
    final answer = await ring(tester);
    await press(tester, 'Accept');

    expect(await answer, isFalse);
    expect(find.text('Call failed'), findsOneWidget);
    expect(find.textContaining('needs the microphone'), findsOneWidget);
    expect(ringingStopped, 1);
  }, variant: askingPlatforms);

  testWidgets('a call that ends while the system asks is not answered',
      (WidgetTester tester) async {
    final systemDialog = Completer<PermissionStatus>();
    microphone.answer = systemDialog.future;
    final answer = await ring(tester);
    await press(tester, 'Accept');
    expect(microphone.requests, 1);
    expect(ringingStopped, 1, reason: 'the user has already responded');

    offerEnd.complete();
    await tester.pumpAndSettle();
    expect(await answer, isFalse,
        reason: 'the next call rings only after this one is answered');

    systemDialog.complete(PermissionStatus.denied);
    await tester.pumpAndSettle();
    expect(find.text('Call failed'), findsNothing,
        reason: 'the call the user accepted is already over');
  }, variant: askingPlatforms);

  testWidgets('Windows and Linux answer without asking',
      (WidgetTester tester) async {
    final answer = await ring(tester);
    await press(tester, 'Accept');

    expect(await answer, isTrue);
    expect(microphone.requests, 0);
  },
      variant: const TargetPlatformVariant({
        TargetPlatform.linux,
        TargetPlatform.windows,
      }));
}
