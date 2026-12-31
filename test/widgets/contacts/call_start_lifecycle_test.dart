import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/calls/mobile_call.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/widgets/contacts/call_start_lifecycle.dart';

import '../../support/app_shell_harness.dart';
import '../../support/fake_contact.dart';
import '../../support/platform/microphone_permission.dart';
import '../../support/scripted_backend.dart';
import '../../support/test_page.dart';

final FakeContact _ines =
    FakeContact(id: 'peer-ines', contactNickname: 'Inês Álvarez');

/// A player whose next sound can be held back while it starts.
class _SlowPlayer extends RecordingSoundPlayer {
  _SlowPlayer(super.handle);

  Completer<void>? starting;

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) async {
    await starting?.future;
    return super.play(bytes: bytes);
  }
}

/// A backend that takes a while to hang up.
class _SlowTelepathy extends ScriptedTelepathy {
  final Completer<void> ended = Completer<void>();

  @override
  Future<void> endCall({int? callId}) => ended.future;
}

void main() {
  late FakeMicrophonePermission mobile;
  late StateController state;
  late RecordingSoundHandle sound;
  late _SlowPlayer player;
  late FakeStartOperation operation;
  late int accepted;
  late Future<void> start;

  /// Whether [start] has completed. A test of a start that must not wait
  /// reads this, because awaiting [start] would wait with it.
  late bool placed;

  setUp(() {
    stubRootBundle(emptyAsset);
    mobile = FakeMicrophonePermission()..install();
    outgoingSoundHandle = null;
    otherSoundHandle = null;
    state = StateController();
    sound = RecordingSoundHandle();
    player = _SlowPlayer(sound);
    operation = FakeStartOperation();
    accepted = 0;
  });
  tearDown(() {
    outgoingSoundHandle = null;
    otherSoundHandle = null;
    state.dispose();
  });

  /// Places a call to Inês whose start request is [startRequest], from a page
  /// of the app. [start] completes when placing it is over.
  Future<void> place(
      WidgetTester tester, Future<int?> Function() startRequest) async {
    await pumpInShell(tester, const TestPage(child: Text('Telepathy home')));
    state.setStatus('Connecting');
    state.setPendingContact(_ines, operation);
    placed = false;
    start = runOutgoingCallStartLifecycle(
      context: tester.element(find.text('Telepathy home')),
      stateController: state,
      telepathy: ScriptedTelepathy(),
      player: player,
      startRequest: startRequest,
      onStartAccepted: () => accepted++,
    ).whenComplete(() => placed = true);
  }

  testWidgets('a call the backend took rings out, and the call can stop it',
      (WidgetTester tester) async {
    await place(tester, () async => 7);
    await tester.pumpAndSettle();
    await start;

    expect(state.callLifecycle, CallLifecycle.connecting);
    expect(state.callId, 7);
    expect(accepted, 1);
    expect(player.playCalls, 1);
    expect(outgoingSoundHandle, same(sound));
    expect(sound.cancelCalls, 0);
  });

  testWidgets('hanging up stops the ringing before the backend is done',
      (WidgetTester tester) async {
    await place(tester, () async => 7);
    await tester.pumpAndSettle();
    await start;
    expect(sound.cancelCalls, 0);

    final _SlowTelepathy telepathy = _SlowTelepathy();
    final Future<void> hangUp = endCallOnScreen(
        stateController: state, telepathy: telepathy, player: player);
    expect(sound.cancelCalls, 1);

    telepathy.ended.complete();
    await tester.pumpAndSettle();
    await hangUp;
    expect(state.callLifecycle, CallLifecycle.idle);
    expect(player.playCalls, 2, reason: 'the call-ended sound');
    expect(sound.cancelCalls, 1, reason: 'it plays to its end');
    expect(otherSoundHandle, same(sound), reason: 'a next call can stop it');
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('a call that connected before its sound loaded stays quiet',
      (WidgetTester tester) async {
    final Completer<ByteData?> asset = Completer<ByteData?>();
    stubRootBundle((String key) =>
        key.contains('outgoing') ? asset.future : emptyAsset(key));
    await place(tester, () async => 7);
    await tester.pump();
    expect(accepted, 1, reason: 'the backend took the request');

    expect(state.handleConnectedEvent(), isTrue);
    asset.complete(ByteData(0));
    await tester.pumpAndSettle();
    await start;

    expect(player.playCalls, 0);
    expect(outgoingSoundHandle, isNull);
  });

  testWidgets('a call that ended while its sound was starting stops the sound',
      (WidgetTester tester) async {
    player.starting = Completer<void>();
    await place(tester, () async => 7);
    await tester.pump();

    state.endOfCall();
    player.starting!.complete();
    await tester.pumpAndSettle();
    await start;

    expect(player.playCalls, 1);
    expect(sound.cancelCalls, 1, reason: 'nothing else would stop it');
    expect(outgoingSoundHandle, isNull);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('a call the backend refuses ends, and says why',
      (WidgetTester tester) async {
    await place(tester,
        () async => throw const DartError(message: 'Inês is not reachable'));
    await tester.pumpAndSettle();
    await start;

    expect(find.text('Call failed'), findsOneWidget);
    expect(find.text('Inês is not reachable'), findsOneWidget);
    expect(state.callLifecycle, CallLifecycle.idle);
    expect(state.pendingContact, isNull);
    expect(accepted, 0);
    expect(player.playCalls, 0);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('a refusal that comes after the user hung up is not reported',
      (WidgetTester tester) async {
    final Completer<int?> request = Completer<int?>();
    await place(tester, () => request.future);
    await tester.pump();

    final _SlowTelepathy telepathy = _SlowTelepathy();
    final Future<void> hangUp = endCallOnScreen(
        stateController: state, telepathy: telepathy, player: player);
    expect(operation.cancelled, isTrue);
    request.completeError(const DartError(message: 'the call was cancelled'));
    await tester.pumpAndSettle();
    await start;

    expect(find.text('Call failed'), findsNothing,
        reason: 'the user already saw the call end');
    expect(state.callLifecycle, CallLifecycle.ending,
        reason: 'the hang-up that began the ending has not returned');

    telepathy.ended.complete();
    await tester.pumpAndSettle();
    await hangUp;
    expect(state.callLifecycle, CallLifecycle.idle);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets(
      'a refusal for a page that is gone ends the call without a dialog',
      (WidgetTester tester) async {
    final Completer<int?> request = Completer<int?>();
    await place(tester, () => request.future);
    await tester.pump();

    await tester.pumpWidget(const SizedBox.shrink());
    request.completeError(const DartError(message: 'Inês is not reachable'));
    await tester.pumpAndSettle();
    await start;

    expect(tester.takeException(), isNull);
    expect(state.callLifecycle, CallLifecycle.idle);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('a start that was cancelled before the backend took it is silent',
      (WidgetTester tester) async {
    await place(tester, () async => null);
    await tester.pumpAndSettle();
    await start;

    expect(state.callLifecycle, CallLifecycle.idle);
    expect(accepted, 0);
    expect(player.playCalls, 0);
    expect(find.text('Call failed'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('hanging up ends a call whose service is still starting',
      (WidgetTester tester) async {
    final Completer<void> service = Completer<void>();
    mobile.start = service.future;
    int requests = 0;
    await place(tester, () async {
      requests++;
      return 7;
    });
    await tester.pump();
    expect(mobile.calls.single.method, 'start');

    final _SlowTelepathy telepathy = _SlowTelepathy();
    final Future<void> hangUp = endCallOnScreen(
        stateController: state, telepathy: telepathy, player: player);
    await tester.pump();
    expect(placed, isTrue);
    expect(state.isStartRequestPending, isFalse);
    expect(mobile.calls.map((c) => c.method), ['start', 'stop']);
    expect(mobile.calls.last.arguments, mobile.calls.first.arguments);
    expect(state.callLifecycle, CallLifecycle.ending,
        reason: 'the hang-up has not returned');

    telepathy.ended.complete();
    await tester.pumpAndSettle();
    await hangUp;
    expect(state.callLifecycle, CallLifecycle.idle);

    // The system reports the service as started only now.
    service.complete();
    await tester.pump(const Duration(seconds: 1));
    expect(requests, 0);
    expect(state.callLifecycle, CallLifecycle.idle);
    expect(mobile.calls.map((c) => c.method), ['start', 'stop']);
  }, variant: mobileApps);

  testWidgets('a block ends a call whose service is still starting',
      (WidgetTester tester) async {
    mobile.start = Completer<void>().future;
    await place(tester, () async => 7);
    await tester.pump();

    // What blocking the peer does before it asks the backend.
    expect(state.beginCallEnding(), isTrue);
    await tester.pump();
    expect(placed, isTrue);
    expect(state.isStartRequestPending, isFalse);
    expect(mobile.calls.map((c) => c.method), ['start', 'stop']);

    state.endOfCall();
    expect(state.callLifecycle, CallLifecycle.idle);
    await tester.pump(const Duration(seconds: 1));
  }, variant: mobileApps);

  testWidgets('a call whose service does not start in time fails, and says so',
      (WidgetTester tester) async {
    mobile.start = Completer<void>().future;
    int requests = 0;
    await place(tester, () async {
      requests++;
      return 7;
    });
    await tester.pump(MobileCall.startLimit);
    await tester.pumpAndSettle();
    expect(placed, isTrue);

    expect(find.text('Call failed'), findsOneWidget);
    expect(find.text('Call audio took too long to start. Try the call again.'),
        findsOneWidget);
    expect(requests, 0);
    expect(state.callLifecycle, CallLifecycle.idle);
    expect(mobile.calls.map((c) => c.method), ['start', 'stop']);
    await tester.pump(const Duration(seconds: 1));
  }, variant: mobileApps);
}
