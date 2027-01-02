import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/app/app.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/app/core_event_handler.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/calls/mobile_call.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';

import '../support/app_shell_harness.dart';
import '../support/fake_contact.dart';
import '../support/platform/microphone_permission.dart';
import '../support/scripted_backend.dart';
import '../support/test_page.dart';

const String _caller = 'incoming-peer-ines';

class _AnsweringTelepathy extends ScriptedTelepathy {
  final List<(int, bool)> answers = <(int, bool)>[];

  /// Whether the offer behind a prompt still stands when the user answers.
  bool offerStands = true;

  @override
  void updateContact({required Contact contact}) {}

  @override
  bool answerCall({required int promptId, required bool accept}) {
    answers.add((promptId, accept));
    return offerStands;
  }
}

/// Gives every sound a handle of its own, and can hold the next one back
/// while it starts.
class _SlowPlayer extends RecordingSoundPlayer {
  _SlowPlayer() : super(RecordingSoundHandle());

  final List<RecordingSoundHandle> started = <RecordingSoundHandle>[];
  final Map<int, Completer<void>> held = <int, Completer<void>>{};
  Completer<void>? holdNext;

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) async {
    playCalls += 1;
    final RecordingSoundHandle handle = RecordingSoundHandle();
    started.add(handle);
    final Completer<void>? hold = holdNext;
    holdNext = null;
    if (hold != null) {
      held[started.length - 1] = hold;
      await hold.future;
    }
    return handle;
  }
}

/// Lets the sound with [index] start at last.
void _release(_SlowPlayer sounds, int index) => sounds.held[index]!.complete();

void main() {
  const ios = TargetPlatformVariant({TargetPlatform.iOS});
  late FakeMicrophonePermission mobile;
  late StateController state;
  late _AnsweringTelepathy telepathy;
  late RecordingSoundPlayer player;
  late RecordingSoundHandle sound;
  late CoreEventHandler events;

  setUp(() {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    stubRootBundle(emptyAsset);
    mobile = FakeMicrophonePermission()..install();
    otherSoundHandle = null;
  });
  tearDown(() => SharedPreferencesAsyncPlatform.instance = null);

  /// Without a [window], the app has no navigator to open a prompt on.
  Future<void> open(WidgetTester tester,
      {bool window = true, RecordingSoundPlayer? sounds}) async {
    telepathy = _AnsweringTelepathy();
    final ProfilesController profiles = await seededProfilesController();
    profiles.addContact('Inês Álvarez', _caller, telepathy: telepathy);
    state = StateController();
    addTearDown(state.dispose);
    sound = RecordingSoundHandle();
    player = sounds ?? RecordingSoundPlayer(sound);
    events = CoreEventHandler(
      profilesController: profiles,
      stateController: state,
      statisticsController: StatisticsController(),
      chatStateController: ChatStateController(player, state),
      soundPlayer: player,
    )..telepathy = telepathy;
    await pumpInShell(
        tester,
        window
            ? const TestPage(child: Text('Telepathy home'))
            : const SizedBox.shrink(),
        navigatorKey: window ? navigatorKey : null);
  }

  /// Delivers [event] without waiting for a prompt that it opens.
  Future<void> deliver(WidgetTester tester, CoreEvent event) async {
    unawaited(events.handle(event));
    await tester.pumpAndSettle();
  }

  Future<void> ring(WidgetTester tester, int promptId,
          {String peerId = _caller}) =>
      deliver(
          tester,
          CoreEvent.incomingCall(
              IncomingCall(promptId: promptId, peerId: peerId)));

  Future<void> press(WidgetTester tester, String label) async {
    await tester.tap(find.widgetWithText(TpButton, label));
    await tester.pumpAndSettle();
  }

  CoreEvent call(int callId, CallState callState) =>
      CoreEvent.call(callId: callId, state: callState);

  List<Map<Object?, Object?>> activityUpdates() => [
        for (final update in mobile.calls.where((c) => c.method == 'activity'))
          update.arguments as Map<Object?, Object?>,
      ];

  testWidgets('the iOS activity follows a direct call while backgrounded',
      (WidgetTester tester) async {
    await open(tester);
    await ring(tester, 7);
    await press(tester, 'Accept');
    expect(mobile.calls.map((c) => c.method), ['start']);

    final generation = mobile.calls.single.arguments;
    final beforeConnected = DateTime.now().millisecondsSinceEpoch;
    await deliver(tester, call(7, const CallState.connected()));
    final activity = activityUpdates().single;
    final startedAt = activity['startedAt'];
    expect(
        startedAt,
        inInclusiveRange(
            beforeConnected, DateTime.now().millisecondsSinceEpoch));
    expect(activity, {
      'generation': generation,
      'name': 'Inês Álvarez',
      'room': false,
      'startedAt': startedAt,
      'muted': false,
      'deafened': false,
      'reconnecting': false,
      'waiting': false,
    });

    addTearDown(() => tester.binding
        .handleAppLifecycleStateChanged(AppLifecycleState.resumed));
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    await events.handle(const CoreEvent.session(
        peerId: 'another-peer', status: SessionStatus.connecting()));
    expect(activityUpdates(), [activity]);
    await events.handle(const CoreEvent.session(
        peerId: _caller, status: SessionStatus.inactive()));
    await events.handle(const CoreEvent.session(
        peerId: _caller, status: SessionStatus.connecting()));
    await tester.pump();
    expect(activityUpdates(), [
      activity,
      {...activity, 'reconnecting': true},
    ]);

    await events.handle(const CoreEvent.session(
        peerId: _caller,
        status: SessionStatus.connected(
            relayed: false, remoteAddress: '192.0.2.42:40142')));
    await tester.pump();
    expect(activityUpdates().last, activity);

    await events
        .handle(call(7, const CallState.callEnded('Connection lost', true)));
    await tester.pump();
    expect(mobile.calls.last, isMethodCall('stop', arguments: generation));
    expect(state.callLifecycle, CallLifecycle.idle);
    await tester.pump(const Duration(seconds: 1));
  }, variant: ios);

  testWidgets('an unavailable iOS activity leaves a Room and mute usable',
      (WidgetTester tester) async {
    await open(tester);
    mobile.activityFailure = PlatformException(code: 'unavailable');
    final room = Room(id: 'room-1', peerIds: [_caller], nickname: 'Café Olé');
    state.setPendingRoom(room);
    expect(await state.mobileCall.start(() => state.hangUp(telepathy)), isTrue);
    final generation = mobile.calls.single.arguments;

    await deliver(tester, call(3, const CallState.waiting()));
    final waiting = activityUpdates().single;
    expect(waiting, {
      'generation': generation,
      'name': 'Café Olé',
      'room': true,
      'startedAt': isA<int>(),
      'muted': false,
      'deafened': false,
      'reconnecting': false,
      'waiting': true,
    });
    expect(state.activeRoom, room);

    await deliver(tester, call(3, const CallState.connected()));
    final active = {...waiting, 'waiting': false};
    await deliver(tester, call(3, const CallState.waiting()));
    expect(activityUpdates(), [waiting, active, waiting]);
    expect(state.status, 'Waiting for peers');
    await deliver(tester, call(3, const CallState.connected()));
    await deliver(tester, call(3, const CallState.roomJoin(_caller)));
    expect(activityUpdates(), [waiting, active, waiting, active]);

    state.mute();
    await tester.pump();
    expect(activityUpdates().last, {...active, 'muted': true});
    await deliver(tester, call(3, const CallState.roomLeave(_caller)));
    expect(activityUpdates().last, {...waiting, 'muted': true});
    expect(state.isMuted, isTrue);
    expect(await state.hangUp(telepathy), isTrue);
    await tester.pump();
    expect(mobile.calls.last, isMethodCall('stop', arguments: generation));
    expect(state.callLifecycle, CallLifecycle.idle);
    await tester.pump(const Duration(seconds: 1));
  }, variant: ios);

  testWidgets('the iOS activity applies mute and unmute once per change',
      (WidgetTester tester) async {
    await open(tester);
    await ring(tester, 7);
    await press(tester, 'Accept');
    final generation = mobile.calls.single.arguments as int;
    await deliver(tester, call(7, const CallState.connected()));
    final active = activityUpdates().single;
    final cues = <String>[];
    stubRootBundle((key) {
      cues.add(key);
      return emptyAsset(key);
    });
    final played = player.playCalls;

    await mobile.setMuted(generation, true);
    expect(state.isMuted, isTrue);
    expect(activityUpdates(), [
      active,
      {...active, 'muted': true}
    ]);
    await mobile.setMuted(generation, true);
    expect(telepathy.mutedValues, [true]);
    expect(player.playCalls, played + 1);
    expect(activityUpdates(), hasLength(2));

    await mobile.setMuted(generation, false);
    await mobile.setMuted(generation, false);
    expect(state.isMuted, isFalse);
    expect(telepathy.mutedValues, [true, false]);
    expect(activityUpdates(), [
      active,
      {...active, 'muted': true},
      active
    ]);
    expect(player.playCalls, played + 2);
    expect(cues, ['assets/sounds/mute.sea', 'assets/sounds/unmute.sea']);

    await mobile.setMuted(generation, true);
    state.deafen();
    final deafened = {...active, 'muted': true, 'deafened': true};
    expect(activityUpdates().last, deafened);
    final updates = activityUpdates().length;
    await mobile.setMuted(generation, false);
    expect(state.isMuted, isTrue);
    expect(telepathy.mutedValues, [true, false, true]);
    expect(player.playCalls, played + 3);
    expect(activityUpdates(), hasLength(updates));

    state.deafen();
    expect(activityUpdates().last, active);
  }, variant: ios);

  testWidgets('stale and ending iOS activities cannot change the microphone',
      (WidgetTester tester) async {
    await open(tester);
    await ring(tester, 7);
    await press(tester, 'Accept');
    final old = mobile.calls.single.arguments as int;
    await deliver(tester, call(7, const CallState.connected()));
    await deliver(tester, call(7, const CallState.callEnded('', true)));

    await ring(tester, 8);
    await press(tester, 'Accept');
    final current = mobile.calls.last.arguments as int;
    await deliver(tester, call(8, const CallState.connected()));
    final updates = activityUpdates();
    final played = player.playCalls;
    await mobile.setMuted(old, true);
    expect(state.isMuted, isFalse);

    expect(state.beginCallEnding(), isTrue);
    await mobile.setMuted(current, true);
    expect(state.isMuted, isFalse);
    expect(telepathy.mutedValues, isEmpty);
    expect(player.playCalls, played);
    expect(activityUpdates(), updates);

    state.endOfCall();
    await tester.pump(const Duration(seconds: 1));
  }, variant: ios);

  testWidgets('an accepted call shows as connecting and then as active',
      (WidgetTester tester) async {
    await open(tester);
    await ring(tester, 7);
    await press(tester, 'Accept');

    expect(telepathy.answers, <(int, bool)>[(7, true)]);
    expect(state.callLifecycle, CallLifecycle.connecting);
    expect(state.pendingContact?.peerId(), _caller);

    await deliver(tester, call(7, const CallState.connected()));
    expect(state.callLifecycle, CallLifecycle.active);
    expect(state.activeContact?.peerId(), _caller);
  });

  testWidgets('a call rings until it is answered, and then says it connected',
      (WidgetTester tester) async {
    await open(tester);
    await ring(tester, 7);
    expect(player.playCalls, 1, reason: 'the ringtone');
    expect(sound.cancelCalls, 0);

    await press(tester, 'Accept');
    expect(sound.cancelCalls, greaterThan(0), reason: 'the ringing stops');

    await deliver(tester, call(7, const CallState.connected()));
    expect(player.playCalls, 2, reason: 'the connected sound');
  });

  for (final (String what, CallState reported) in <(String, CallState)>[
    ('is answered', const CallState.connected()),
    ('ends', const CallState.callEnded('', true)),
  ]) {
    testWidgets('an outgoing call stops ringing once it $what',
        (WidgetTester tester) async {
      await open(tester);
      state.setStatus('Connecting');
      state.setPendingContact(
          FakeContact(id: _caller, contactNickname: 'Inês Álvarez'),
          FakeStartOperation());
      state.settleStart(7);
      final RecordingSoundHandle ringing = RecordingSoundHandle();
      outgoingSoundHandle = ringing;
      addTearDown(() => outgoingSoundHandle = null);

      await deliver(tester, call(7, reported));

      expect(ringing.cancelCalls, 1);
      await tester.pump(const Duration(seconds: 1));
    });
  }

  testWidgets('a call that rings while the app has no window is declined',
      (WidgetTester tester) async {
    await open(tester, window: false);

    await ring(tester, 7);

    expect(telepathy.answers, <(int, bool)>[(7, false)]);
    expect(player.playCalls, 1);
    expect(sound.cancelCalls, greaterThan(0),
        reason: 'a ringtone nobody can answer is stopped');
    expect(state.callLifecycle, CallLifecycle.idle);
  });

  testWidgets('an offer that ends closes its prompt and shows no call',
      (WidgetTester tester) async {
    await open(tester);
    await ring(tester, 7);
    expect(find.widgetWithText(TpButton, 'Accept'), findsOneWidget);

    // The end of another offer leaves the prompt open.
    await deliver(tester, const CoreEvent.incomingCallClosed(promptId: 6));
    expect(find.widgetWithText(TpButton, 'Accept'), findsOneWidget);

    await deliver(tester, const CoreEvent.incomingCallClosed(promptId: 7));
    expect(find.widgetWithText(TpButton, 'Accept'), findsNothing);
    expect(telepathy.answers, <(int, bool)>[(7, false)]);
    expect(state.callLifecycle, CallLifecycle.idle);
  });

  testWidgets('an answer that comes too late shows no call',
      (WidgetTester tester) async {
    await open(tester);
    telepathy.offerStands = false;
    await ring(tester, 7);
    await press(tester, 'Accept');

    expect(telepathy.answers, <(int, bool)>[(7, true)]);
    expect(state.callLifecycle, CallLifecycle.idle);
    expect(state.pendingContact, isNull);
  });

  testWidgets('an answer that comes too late stops the call service',
      (WidgetTester tester) async {
    await open(tester);
    telepathy.offerStands = false;
    await ring(tester, 7);
    await press(tester, 'Accept');

    expect(telepathy.answers, <(int, bool)>[(7, true)]);
    expect(state.callLifecycle, CallLifecycle.idle);
    expect(mobile.calls.map((c) => c.method), ['start', 'stop']);
  }, variant: mobileApps);

  testWidgets('a call accepted while its service cannot start is declined',
      (WidgetTester tester) async {
    final Completer<void> ready = Completer<void>();
    mobile.start = ready.future;
    await open(tester);
    await ring(tester, 7);
    await press(tester, 'Accept');

    // Android refuses the service once the app is behind another one.
    ready.completeError(PlatformException(
        code: 'unavailable',
        message: 'Open Telepathy and allow microphone access'));
    await tester.pumpAndSettle();

    expect(telepathy.answers, <(int, bool)>[(7, false)]);
    expect(state.hasLiveCall, isFalse);
    expect(find.textContaining('Could not start call audio'), findsOneWidget);
    expect(mobile.calls.map((c) => c.method), ['start', 'stop']);
  }, variant: mobileApps);

  testWidgets('a stale hang-up cannot end the next call', (tester) async {
    await open(tester);
    await ring(tester, 7);
    await press(tester, 'Accept');
    final old = mobile.calls.single.arguments as int;
    await deliver(tester, call(7, const CallState.callEnded('', true)));
    expect(mobile.calls.last.method, 'stop');
    expect(mobile.calls.last.arguments, old);

    await ring(tester, 8);
    await press(tester, 'Accept');
    final current = mobile.calls.last.arguments as int;
    await mobile.hangUp(old);
    expect(state.callId, 8);
    await mobile.hangUp(current);
    await tester.pump(const Duration(seconds: 1));
    expect(state.callLifecycle, CallLifecycle.idle);
    expect(mobile.calls.last.method, 'stop');
    expect(mobile.calls.last.arguments, current);
  }, variant: mobileApps);

  testWidgets('an offer that ends while its service starts is declined at once',
      (tester) async {
    final ready = Completer<void>();
    mobile.start = ready.future;
    await open(tester);
    await ring(tester, 7);
    await press(tester, 'Accept');
    expect(telepathy.answers, isEmpty);
    await deliver(tester, const CoreEvent.incomingCallClosed(promptId: 7));
    expect(telepathy.answers, [(7, false)]);
    expect(state.hasLiveCall, isFalse);
    expect(mobile.calls.map((c) => c.method), ['start', 'stop']);
    expect(mobile.calls.last.arguments, mobile.calls.first.arguments);

    // The system reports the service as started only now.
    ready.complete();
    await tester.pumpAndSettle();
    expect(telepathy.answers, [(7, false)]);
    expect(state.hasLiveCall, isFalse);

    mobile.start = null;
    await ring(tester, 8);
    await press(tester, 'Accept');
    expect(telepathy.answers.last, (8, true));
    expect(state.callId, 8);
    expect(mobile.calls.map((c) => c.method), ['start', 'stop', 'start']);
  }, variant: mobileApps);

  testWidgets('a call accepted while its service does not start is declined',
      (WidgetTester tester) async {
    mobile.start = Completer<void>().future;
    await open(tester);
    await ring(tester, 7);
    await press(tester, 'Accept');
    expect(telepathy.answers, isEmpty);

    await tester.pump(MobileCall.startLimit);
    await tester.pumpAndSettle();
    expect(telepathy.answers, <(int, bool)>[(7, false)]);
    expect(state.hasLiveCall, isFalse);
    expect(find.text('Call audio took too long to start. Try the call again.'),
        findsOneWidget);
    expect(mobile.calls.map((c) => c.method), ['start', 'stop']);
  }, variant: mobileApps);

  testWidgets('a call from a stranger or during another call is declined',
      (WidgetTester tester) async {
    await open(tester);
    await ring(tester, 7, peerId: 'unknown-peer');
    expect(telepathy.answers, <(int, bool)>[(7, false)]);

    await ring(tester, 8);
    await press(tester, 'Accept');
    await ring(tester, 9);
    expect(telepathy.answers, <(int, bool)>[(7, false), (8, true), (9, false)]);
    expect(find.widgetWithText(TpButton, 'Accept'), findsNothing);
    expect(state.callId, 8, reason: 'the call on screen is left alone');
  });

  testWidgets('a prompt that fails to open is declined',
      (WidgetTester tester) async {
    await open(tester);
    stubRootBundle((String key) => throw StateError('no ringtone'));

    await expectLater(
        events.handle(const CoreEvent.incomingCall(
            IncomingCall(promptId: 7, peerId: _caller))),
        throwsA(anything));

    expect(telepathy.answers, <(int, bool)>[(7, false)]);
    expect(state.callLifecycle, CallLifecycle.idle);
  });

  testWidgets('the end of a call says why, unless the user hung up',
      (WidgetTester tester) async {
    await open(tester);
    await ring(tester, 7);
    await press(tester, 'Accept');
    await deliver(tester, call(7, const CallState.connected()));

    await deliver(
        tester, call(6, const CallState.callEnded('An earlier call', true)));
    expect(state.callLifecycle, CallLifecycle.active);
    await deliver(
        tester, call(7, const CallState.callEnded('Microphone error', true)));
    expect(state.callLifecycle, CallLifecycle.idle);
    expect(find.text('Call failed (remote)'), findsOneWidget);
    expect(find.text('Microphone error'), findsOneWidget);
    await press(tester, 'Close');

    await ring(tester, 8);
    await press(tester, 'Accept');
    await deliver(tester, call(8, const CallState.connected()));
    state.beginCallEnding();
    await deliver(tester, call(8, const CallState.callEnded('Hung up', false)));
    expect(find.text('Hung up'), findsNothing);
    expect(state.callLifecycle, CallLifecycle.ending,
        reason: 'the hang-up ends the call itself once the backend is done');
  });

  testWidgets('a call that ended without a reason opens no dialog',
      (WidgetTester tester) async {
    await open(tester);
    await ring(tester, 7);
    await press(tester, 'Accept');
    await deliver(tester, call(7, const CallState.connected()));

    await deliver(tester, call(7, const CallState.callEnded('', true)));

    expect(state.callLifecycle, CallLifecycle.idle);
    expect(find.byType(TpDialog), findsNothing);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('a sound that loads too late does not play for the next call',
      (WidgetTester tester) async {
    await open(tester);
    final sound = Completer<ByteData?>();
    stubRootBundle((String key) =>
        key.contains('connected') ? sound.future : emptyAsset(key));
    for (final int callId in <int>[7, 8]) {
      await ring(tester, callId);
      await press(tester, 'Accept');
      await deliver(tester, call(callId, const CallState.connected()));
      if (callId == 7) {
        await deliver(tester, call(7, const CallState.callEnded('', true)));
      }
    }
    final int played = player.playCalls;

    sound.complete(ByteData(0));
    await tester.pumpAndSettle();

    expect(player.playCalls, played + 1, reason: 'only call 8 connected');
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets(
      'the reason a call ended shows at once, and its sound stays out of the '
      'next call', (WidgetTester tester) async {
    await open(tester);
    final sound = Completer<ByteData?>();
    stubRootBundle((String key) =>
        key.contains('call_ended') ? sound.future : emptyAsset(key));
    await ring(tester, 7);
    await press(tester, 'Accept');
    await deliver(tester, call(7, const CallState.connected()));

    await deliver(
        tester, call(7, const CallState.callEnded('Microphone error', true)));
    expect(find.text('Call failed (remote)'), findsOneWidget,
        reason: 'the reason does not wait for the sound to load');
    expect(find.text('Microphone error'), findsOneWidget);
    await press(tester, 'Close');

    await tester.pump(const Duration(seconds: 1));
    await ring(tester, 8);
    await press(tester, 'Accept');
    await deliver(tester, call(8, const CallState.connected()));
    final int played = player.playCalls;

    sound.complete(ByteData(0));
    await tester.pumpAndSettle();

    expect(player.playCalls, played,
        reason: 'call 8 is on screen, and nothing ended in it');
    expect(find.text('Microphone error'), findsNothing);
    expect(state.callLifecycle, CallLifecycle.active);
  });

  testWidgets(
      'a call-ended sound that only starts once the next call is on screen '
      'is stopped', (WidgetTester tester) async {
    final _SlowPlayer sounds = _SlowPlayer();
    await open(tester, sounds: sounds);
    await ring(tester, 7);
    await press(tester, 'Accept');
    await deliver(tester, call(7, const CallState.connected()));

    // The output device takes its time to start the call-ended sound.
    sounds.holdNext = Completer<void>();
    await deliver(tester, call(7, const CallState.callEnded('', true)));
    final int callEnded = sounds.started.length - 1;
    await tester.pump(const Duration(seconds: 1));
    await ring(tester, 8);
    await press(tester, 'Accept');
    await deliver(tester, call(8, const CallState.connected()));
    final RecordingSoundHandle connected = sounds.started.last;
    expect(otherSoundHandle, same(connected));

    final List<RecordingSoundHandle> before =
        List<RecordingSoundHandle>.of(sounds.started);
    _release(sounds, callEnded);
    await tester.pumpAndSettle();

    expect(sounds.started, before, reason: 'nothing more was played');
    expect(sounds.started[callEnded].cancelCalls, 1,
        reason: 'nothing else would stop the sound of the earlier call');
    expect(otherSoundHandle, same(connected),
        reason: 'the handle of the call on screen stays the one to stop');
  });

  testWidgets(
      'a connected sound that only starts once its call ended is stopped',
      (WidgetTester tester) async {
    final _SlowPlayer sounds = _SlowPlayer();
    await open(tester, sounds: sounds);
    await ring(tester, 7);
    await press(tester, 'Accept');

    sounds.holdNext = Completer<void>();
    await deliver(tester, call(7, const CallState.connected()));
    final int connected = sounds.started.length - 1;
    await deliver(tester, call(7, const CallState.callEnded('', true)));
    final RecordingSoundHandle callEnded = sounds.started.last;
    expect(otherSoundHandle, same(callEnded));

    _release(sounds, connected);
    await tester.pumpAndSettle();

    expect(sounds.started[connected].cancelCalls, 1);
    expect(otherSoundHandle, same(callEnded));
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('an offer that is reported as ended twice is declined once',
      (WidgetTester tester) async {
    await open(tester);
    final ringtone = Completer<ByteData?>();
    stubRootBundle((String key) =>
        key.contains('incoming') ? ringtone.future : emptyAsset(key));
    await ring(tester, 7);

    // The prompt still waits for its ringtone, so the offer is still listed.
    await events.handle(const CoreEvent.incomingCallClosed(promptId: 7));
    await events.handle(const CoreEvent.incomingCallClosed(promptId: 7));

    ringtone.complete(ByteData(0));
    await tester.pumpAndSettle();
    expect(find.widgetWithText(TpButton, 'Accept'), findsNothing);
    expect(telepathy.answers, <(int, bool)>[(7, false)]);
    expect(state.callLifecycle, CallLifecycle.idle);
  });

  testWidgets('a room shows who is there', (WidgetTester tester) async {
    await open(tester);
    state.setPendingRoom(
        Room(id: 'room-1', peerIds: <String>[_caller], nickname: 'Café Olé'));
    await deliver(tester, call(3, const CallState.waiting()));
    expect(state.status, 'Waiting for peers');

    await deliver(tester, call(3, const CallState.roomJoin(_caller)));
    expect(state.activeRoom?.online, contains(_caller));
    await deliver(tester, call(2, const CallState.roomLeave(_caller)));
    expect(state.activeRoom?.online, contains(_caller),
        reason: 'that was an earlier room');
    await deliver(tester, call(3, const CallState.roomLeave(_caller)));
    expect(state.activeRoom?.online, isEmpty);
  });
}
