import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/calls/mobile_call.dart';

import '../../support/platform/microphone_permission.dart';

void main() {
  late FakeMicrophonePermission system;

  setUp(() => system = FakeMicrophonePermission()..install());

  Future<void> hangUp() async {}

  testWidgets('a controller that goes away ends the start of its call',
      (WidgetTester tester) async {
    system.start = Completer<void>().future;
    final StateController state = StateController();
    bool? running;
    unawaited(
        state.mobileCall.start(hangUp).then((bool value) => running = value));
    await tester.pump();
    expect(running, isNull);

    state.dispose();
    await tester.pump();
    expect(running, isFalse);
    expect(system.calls.map((c) => c.method), ['start', 'stop']);
    expect(system.calls.last.arguments, system.calls.first.arguments);
  }, variant: mobileApps);

  testWidgets('a system that does not answer within the limit fails the start',
      (WidgetTester tester) async {
    system.start = Completer<void>().future;
    final MobileCall call = MobileCall();
    Object? failure;
    unawaited(call.start(hangUp).then<void>((_) {}, onError: (Object error) {
      failure = error;
    }));

    await tester.pump(MobileCall.startLimit - const Duration(milliseconds: 1));
    expect(failure, isNull);
    expect(system.calls.single.method, 'start');

    await tester.pump(const Duration(milliseconds: 1));
    expect(
        failure,
        isA<DartError>().having((e) => e.message, 'message',
            'Call audio took too long to start. Try the call again.'));
    expect(system.calls.map((c) => c.method), ['start', 'stop']);
    expect(system.calls.last.arguments, system.calls.first.arguments);
  }, variant: mobileApps);

  testWidgets('a late answer for a stopped call leaves the next call alone',
      (WidgetTester tester) async {
    final Completer<void> first = Completer<void>();
    final Completer<void> second = Completer<void>();
    final MobileCall call = MobileCall();

    system.start = first.future;
    bool? firstRunning;
    unawaited(call.start(hangUp).then((bool value) => firstRunning = value));
    await tester.pump();
    call.stop();
    await tester.pump();
    expect(firstRunning, isFalse);

    system.start = second.future;
    bool? running;
    unawaited(call.start(hangUp).then((bool value) => running = value));
    await tester.pump();
    first.complete();
    await tester.pump();
    expect(running, isNull, reason: 'the answer was for the first call');

    second.complete();
    await tester.pump();
    expect(running, isTrue);
    expect(system.calls.map((c) => c.method), ['start', 'stop', 'start']);
    call.stop();
    await tester.pump();
  }, variant: mobileApps);

  testWidgets('cancelling the start leaves a call that runs',
      (WidgetTester tester) async {
    final MobileCall call = MobileCall();
    expect(await call.start(hangUp), isTrue);

    call.cancelStart();
    await tester.pump();
    expect(system.calls.single.method, 'start');

    call.stop();
    await tester.pump();
    expect(system.calls.map((c) => c.method), ['start', 'stop']);
  }, variant: mobileApps);
}
