import 'dart:async';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/models/room.dart';
import '../support/fake_contact.dart';

Room _roomFixture(String id) => Room(
      id: id,
      peerIds: <String>[],
      nickname: 'Room $id',
    );

VideoSessionIdentity _videoIdentity(String peerId, int value) =>
    VideoSessionIdentity(
      peerId: peerId,
      sessionId: VideoSessionId(
        field0: U8Array16(Uint8List.fromList(List<int>.filled(16, value))),
      ),
    );

VideoLifecycleEvent _videoEvent({
  required VideoSessionIdentity identity,
  required VideoRole role,
  required VideoPhase phase,
}) =>
    VideoLifecycleEvent(
      identity: identity,
      role: role,
      source: VideoSource.display,
      phase: phase,
    );

void _activateVideoCall(StateController controller) {
  controller.promotePendingCallAttempt(
    controller.setPendingContact(
      FakeContact(id: 'peer-a', contactNickname: 'Alice Ng'),
    ),
  );
}

void main() {
  group('StateController.runAudioTest', () {
    test('clears inAudioTest after a successful audio test', () async {
      final controller = StateController();
      final completer = Completer<void>();

      final audioTest = controller.runAudioTest(() => completer.future);

      expect(controller.inAudioTest, isTrue);
      expect(controller.status, 'In Audio Test');

      completer.complete();
      await audioTest;

      expect(controller.inAudioTest, isFalse);
      expect(controller.status, 'Inactive');
    });

    test('clears inAudioTest after a DartError', () async {
      final controller = StateController();
      final completer = Completer<void>();

      final audioTest = controller.runAudioTest(() => completer.future);

      expect(controller.inAudioTest, isTrue);
      expect(controller.status, 'In Audio Test');

      completer.completeError(const DartError(message: 'boom'));

      await expectLater(audioTest, throwsA(isA<DartError>()));

      expect(controller.inAudioTest, isFalse);
      expect(controller.status, 'Inactive');
    });
  });

  group('StateController call lifecycle', () {
    test('starts in the idle lifecycle with no live call', () {
      final controller = StateController();
      expect(controller.callLifecycle, CallLifecycle.idle);
      expect(controller.hasLiveCall, isFalse);
      expect(controller.isCallActive, isFalse);
    });

    test('setPendingRoom moves to connecting and exposes a live call', () {
      final controller = StateController();
      controller.setPendingRoom(_roomFixture('room-1'));

      expect(controller.pendingRoom, isNotNull);
      expect(controller.callLifecycle, CallLifecycle.connecting);
      expect(controller.hasLiveCall, isTrue);
      expect(controller.isCallActive, isFalse);
    });

    test('promoting a pending room attempt clears the pending slot', () {
      final controller = StateController();
      final room = _roomFixture('room-2');
      final attempt = controller.setPendingRoom(room);
      controller.promotePendingCallAttempt(attempt);

      expect(controller.pendingRoom, isNull);
      expect(controller.callLifecycle, CallLifecycle.active);
      expect(controller.hasLiveCall, isTrue);
      expect(controller.isCallActive, isTrue);
    });

    test('endOfCall from connecting (room) clears lifecycle to idle', () {
      final controller = StateController();
      controller.setPendingRoom(_roomFixture('room-3'));
      expect(controller.hasLiveCall, isTrue);

      controller.endOfCall();

      expect(controller.callLifecycle, CallLifecycle.idle);
      expect(controller.hasLiveCall, isFalse);
      expect(controller.pendingRoom, isNull);
      expect(controller.activeRoom, isNull);
    });

    test('endOfCall resets lifecycle so a late backend echo is suppressed', () {
      final controller = StateController();
      controller.setPendingRoom(_roomFixture('room-4'));
      controller.endOfCall();

      // Lifecycle is idle after hangup, so a trailing backend CallEnded must
      // NOT be considered a live call. The main.dart gate relies on this so it
      // does not surface a failure dialog after a local hangup.
      expect(controller.callLifecycle, CallLifecycle.idle);
      expect(controller.hasLiveCall, isFalse);
    });

    test('setStatus(Inactive) clears any leftover pending room slot', () {
      final controller = StateController();
      controller.setPendingRoom(_roomFixture('room-5'));

      controller.setStatus('Inactive');

      expect(controller.callLifecycle, CallLifecycle.idle);
      expect(controller.pendingRoom, isNull);
      expect(controller.hasLiveCall, isFalse);
    });

    test(
        'fast backend CallEnded during room setup is observed by the gate '
        'and clears the lifecycle to idle', () {
      final controller = StateController();
      final room = _roomFixture('fast-fail');

      // Mirror exactly what `room_widget.dart` does before awaiting `joinRoom`.
      controller.setStatus('Connecting');
      controller.setPendingRoom(room);
      expect(controller.hasLiveCall, isTrue,
          reason: 'gate must be open while we are negotiating');

      // Production handler invoked by `main.dart`'s `callState()` switch once
      // the gate observes the `CallEnded` event. Dialog surfacing is owned by
      // `main.dart`, so the controller-level contract is only that the
      // lifecycle clears to idle while the gate was open.
      controller.endOfCall();

      expect(controller.callLifecycle, CallLifecycle.idle);
      expect(controller.hasLiveCall, isFalse);
      expect(controller.pendingRoom, isNull);
    });

    test(
        'fast backend Connected during outgoing setup promotes lifecycle '
        'to active and clears the pending slot', () {
      final controller = StateController();
      controller.setStatus('Connecting');
      final room = _roomFixture('connects-fast');
      controller.setPendingRoom(room);

      // Production handler invoked by `main.dart`'s `callState()` switch.
      final accepted =
          controller.handleConnectedEvent(controller.currentCallAttempt);

      expect(accepted, isTrue,
          reason: 'first Connected must promote the connecting lifecycle');
      expect(controller.callLifecycle, CallLifecycle.active);
      expect(controller.hasLiveCall, isTrue);
      expect(controller.pendingRoom, isNull);
      expect(controller.status, 'Active');
      expect(controller.activeRoom, same(room));
    });

    test(
        'room Connected after Waiting resets stale status and runs the '
        'connected path', () {
      // Regression: previously a `Connected` event arriving after `Waiting`
      // was discarded because `promotePendingCallAttempt` returned false on
      // the already-active lifecycle. The stale `Waiting for peers` status
      // lingered and the connected sound was suppressed.
      final controller = StateController();
      controller.setStatus('Connecting');
      final room = _roomFixture('waiting-then-connected');
      controller.setPendingRoom(room);

      // `main.dart`'s `callState()` promotes the room on `Waiting` so the
      // call controls render, then surfaces the waiting status. Both calls
      // are production handlers exercised verbatim here.
      controller.promotePendingCallAttempt(controller.currentCallAttempt);
      controller.setStatus('Waiting for peers');

      expect(controller.callLifecycle, CallLifecycle.active);
      expect(controller.status, 'Waiting for peers');
      expect(controller.activeRoom, same(room));

      // Production handler invoked when the `Connected` event arrives. Must
      // NOT be rejected just because the room is already active after the
      // earlier `Waiting` promotion.
      final accepted =
          controller.handleConnectedEvent(controller.currentCallAttempt);

      expect(accepted, isTrue,
          reason:
              'connected path must run for an already-active room after Waiting');
      expect(controller.callLifecycle, CallLifecycle.active);
      expect(controller.status, 'Active',
          reason: 'stale Waiting-for-peers label must be cleared');
      expect(controller.activeRoom, same(room));
    });

    test(
        'Connected is rejected in idle and ending lifetimes even for the '
        'current attempt', () {
      final controller = StateController();
      final attempt = controller.setPendingRoom(_roomFixture('idle-reject'));
      // Move to active then explicitly to ending without going through the
      // connected handler.
      controller.promotePendingCallAttempt(attempt);
      controller.beginCallEnding();
      expect(controller.callLifecycle, CallLifecycle.ending);

      expect(controller.handleConnectedEvent(attempt), isFalse,
          reason: 'ending lifecycle must reject a trailing Connected');
      expect(controller.callLifecycle, CallLifecycle.ending);

      controller.endOfCall();
      expect(controller.callLifecycle, CallLifecycle.idle);
      expect(controller.handleConnectedEvent(null), isFalse,
          reason: 'idle lifecycle must reject a stray Connected');
    });

    test('a local hangup that races a trailing backend CallEnded stays silent',
        () {
      final controller = StateController();
      controller.setStatus('Connecting');
      controller.setPendingRoom(_roomFixture('local-hangup'));

      // Widget sets lifecycle to idle before the backend echo of `CallEnded`.
      controller.endOfCall();

      // The `main.dart` gate observes `hasLiveCall == false` and drops the
      // trailing `CallEnded`. The controller's job is to expose that gate
      // state correctly so the late event is silently ignored.
      expect(controller.hasLiveCall, isFalse,
          reason: 'late backend echo after a local hangup must be dropped');
      expect(controller.callLifecycle, CallLifecycle.idle);
    });

    test(
        'pending-contact path: lifecycle moves to connecting, the fake '
        'contact occupies the pending slot, fast CallEnded clears everything, '
        'and a late promotion after endOfCall is skipped', () {
      // Mirrors exactly what `contact_widget.dart` does when the user taps the
      // call icon: setStatus('Connecting') then setPendingContact(...) before
      // awaiting `Telepathy.startCall()`. The native bridge is not initialized
      // in this unit-test harness, so a real `Contact` cannot be constructed;
      // `FakeContact` stands in for it.
      final controller = StateController();
      final alice = FakeContact(
        id: 'alice-12D3KooWAlicePeerIdExampleString',
        contactNickname: 'Alice Ng',
      );

      controller.setStatus('Connecting');
      controller.setPendingContact(alice);

      expect(controller.callLifecycle, CallLifecycle.connecting,
          reason: 'pending-contact transition must open the gate');
      expect(controller.hasLiveCall, isTrue,
          reason: 'gate must observe the connecting phase');
      expect(controller.pendingContact, same(alice),
          reason: 'pending-contact slot must own the captured target');

      // Production handler invoked by `main.dart` once the gate observes the
      // `CallEnded` event. Dialog surfacing is owned by `main.dart`.
      controller.endOfCall();

      expect(controller.callLifecycle, CallLifecycle.idle,
          reason: 'CallEnded must drop the connecting phase immediately');
      expect(controller.hasLiveCall, isFalse,
          reason: 'gate must close once CallEnded lands');
      expect(controller.pendingContact, isNull,
          reason: 'pending slot must be cleared once CallEnded lands');

      // A late promotion after endOfCall() must be skipped so the
      // call does not resurrect and the timer does not restart.
      controller.promotePendingCallAttempt(controller.currentCallAttempt);
      expect(controller.callLifecycle, CallLifecycle.idle,
          reason: 'post-endOfCall promotion must be skipped');
      expect(controller.pendingContact, isNull,
          reason: 'pending slot stays cleared');
      expect(controller.hasLiveCall, isFalse,
          reason: 'gate must stay closed after a skipped promotion');
    });

    test(
        'fast CallEnded before the start future resumes: promotion '
        'returns false and does not resurrect the call', () {
      // Race scenario: the widget has called setPendingContact, the backend
      // fires a CallEnded callback that endOfCall()s the controller to idle,
      // and then the `await startCall` future resumes. The connected
      // callback's atomic promotion must reject the old attempt so the call
      // does not come back.
      final controller = StateController();
      final contact = FakeContact(
        id: 'fast-end-race',
        contactNickname: 'Race Target',
      );

      controller.setStatus('Connecting');
      final attempt = controller.setPendingContact(contact);
      expect(controller.hasLiveCall, isTrue,
          reason: 'gate must be open while we are negotiating');

      // Production handler: `endOfCall()` is what `main.dart` invokes once
      // the gate observes the `CallEnded` event.
      controller.endOfCall();

      final promoted = controller.promotePendingCallAttempt(attempt);
      expect(promoted, isFalse,
          reason:
              'promote must refuse after a racing endOfCall cleared the lifecycle');
      expect(controller.callLifecycle, CallLifecycle.idle,
          reason: 'lifecycle must stay idle after the racing endOfCall');
      expect(controller.hasLiveCall, isFalse, reason: 'gate must stay closed');
      expect(controller.pendingContact, isNull,
          reason: 'pending slot must be cleared');
    });

    test('a delayed Connected callback cannot promote a newer attempt', () {
      final controller = StateController();
      final firstAttempt = controller.setPendingRoom(_roomFixture('first'));
      controller.endOfCall();
      final secondRoom = _roomFixture('second');
      final secondAttempt = controller.setPendingRoom(secondRoom);

      expect(controller.promotePendingCallAttempt(firstAttempt), isFalse);
      expect(controller.pendingRoom, same(secondRoom));
      expect(controller.callLifecycle, CallLifecycle.connecting);

      expect(controller.promotePendingCallAttempt(secondAttempt), isTrue);
      expect(controller.activeRoom, same(secondRoom));
    });

    test(
        'second call tap during connecting: hasLiveCall guard rejects the tap '
        'and the first call is not disturbed', () {
      // Widget check `if (stateController.hasLiveCall) return error`. Simulate a
      // first call still in the connecting phase, then a second tap that
      // observes hasLiveCall == true.
      final controller = StateController();
      final firstRoom = _roomFixture('first');
      controller.setStatus('Connecting');
      controller.setPendingRoom(firstRoom);

      expect(controller.hasLiveCall, isTrue,
          reason: 'first call is in connecting phase, gate is open');
      expect(controller.pendingRoom, firstRoom,
          reason: 'pending slot still holds the first target');

      final secondBlocked = controller.hasLiveCall;
      expect(secondBlocked, isTrue,
          reason: 'second tap must observe a live call in the controller');

      expect(controller.pendingRoom, firstRoom,
          reason: 'first call slot must be undisturbed by the rejected tap');
    });

    test('promotion accepts current attempt and rejects stale attempt', () {
      final controller = StateController();
      final first = _roomFixture('promote-1');

      controller.setStatus('Connecting');
      final attempt = controller.setPendingRoom(first);

      final wrongResult = controller.promotePendingCallAttempt(attempt! - 1);
      expect(wrongResult, isFalse, reason: 'promote must refuse stale attempt');
      expect(controller.callLifecycle, CallLifecycle.connecting,
          reason: 'lifecycle must stay connecting on a rejected promote');
      expect(controller.pendingRoom, first,
          reason: 'pending slot must stay intact on a rejected promote');

      final okResult = controller.promotePendingCallAttempt(attempt);
      expect(okResult, isTrue,
          reason: 'promote must accept the same room instance');
      expect(controller.callLifecycle, CallLifecycle.active,
          reason: 'lifecycle must advance to active on success');
      expect(controller.pendingRoom, isNull,
          reason: 'pending slot must be cleared on success');
      expect(controller.activeRoom, first,
          reason: 'active room must be the promoted one');
    });

    test('ending keeps backend-mutating controls blocked until confirmation',
        () {
      final controller = StateController();
      final attempt = controller.setPendingRoom(_roomFixture('ending'));
      controller.promotePendingCallAttempt(attempt);

      expect(controller.beginCallEnding(), isTrue);
      expect(controller.callLifecycle, CallLifecycle.ending);
      expect(controller.blockAudioChanges, isTrue,
          reason:
              'profile and device actions must stay blocked during teardown');

      controller.endOfCall();
      expect(controller.blockAudioChanges, isFalse);
    });
  });

  group('StateController video lifecycle', () {
    late StateController state;
    setUp(() {
      state = StateController();
      _activateVideoCall(state);
    });

    VideoLifecycleEvent event(int id, VideoRole role,
            {VideoPhase phase = VideoPhase.active, String peer = 'peer-a'}) =>
        _videoEvent(
            identity: _videoIdentity(peer, id), role: role, phase: phase);

    Future<void> deliver(
            VideoLifecycleEvent notification, VideoLifecycleEvent? snapshot) =>
        state.refreshVideoSession(({required contact}) async {
          expect(contact, same(state.activeContact));
          return snapshot;
        }, notification: notification);

    test(
        'first callback from an old share after same-peer redial refreshes the new call',
        () async {
      final contact = state.activeContact!;
      state.endOfCall();
      state.promotePendingCallAttempt(state.setPendingContact(contact));
      final stale = event(1, VideoRole.sender);
      await deliver(stale, null);
      expect(state.isSendingScreenshare, isFalse);

      final current = event(2, VideoRole.receiver);
      await deliver(
          event(1, VideoRole.sender, phase: VideoPhase.terminal), current);
      expect(state.isReceivingScreenshare, isTrue);
      await deliver(stale, null);
      expect(state.isReceivingScreenshare, isFalse);
      expect(state.isSendingScreenshare, isFalse);
    });

    for (final olderIsActive in [false, true]) {
      test(
          'out-of-order snapshot reads keep the newer session (older active=$olderIsActive)',
          () async {
        final old = event(1, VideoRole.sender);
        final current = event(2, VideoRole.receiver);
        final first = Completer<VideoLifecycleEvent?>();
        final second = Completer<VideoLifecycleEvent?>();
        final pending = state.refreshVideoSession(
            ({required contact}) => first.future,
            notification: old);
        final newer = state.refreshVideoSession(
            ({required contact}) => second.future,
            notification: old);
        second.complete(current);
        await newer;
        first.complete(olderIsActive ? old : null);
        await pending;
        expect(state.isReceivingScreenshare, isTrue);
        expect(state.isSendingScreenshare, isFalse);
      });
    }

    test('a newer empty slot invalidates an outstanding activation read',
        () async {
      final active = event(1, VideoRole.sender);
      final first = Completer<VideoLifecycleEvent?>();
      final connectingRead =
          state.refreshVideoSession(({required contact}) => first.future);
      await deliver(active, null);
      first.complete(active);
      await connectingRead;
      expect(state.isSendingScreenshare, isFalse);
    });

    test(
        'direct call activation reads the share even if its notifications arrived while connecting',
        () async {
      final active = event(1, VideoRole.receiver);
      final target = state.activeContact!;
      state.endOfCall();
      final attempt = state.setPendingContact(target);
      await deliver(active, active);
      expect(state.isReceivingScreenshare, isFalse);
      state.promotePendingCallAttempt(attempt);
      await state.refreshVideoSession(({required contact}) async => active);
      expect(state.isReceivingScreenshare, isTrue);
      state.beginCallEnding();
      expect(state.isReceivingScreenshare, isFalse);
    });

    test('a pending read cannot install a share after same-peer redial',
        () async {
      final old = event(1, VideoRole.receiver);
      final first = Completer<VideoLifecycleEvent?>();
      final pending = state.refreshVideoSession(
          ({required contact}) => first.future,
          notification: old);
      final contact = state.activeContact!;
      state.endOfCall();
      state.promotePendingCallAttempt(state.setPendingContact(contact));
      first.complete(old);
      await pending;
      expect(state.isReceivingScreenshare, isFalse);
    });

    test(
        'inactive, room, ending, and other-peer events never query a direct share',
        () async {
      var reads = 0;
      Future<void> notify(String peer) =>
          state.refreshVideoSession(({required contact}) async {
            reads++;
            return event(2, VideoRole.receiver);
          }, notification: event(1, VideoRole.sender, peer: peer));

      await notify('peer-b');
      state.beginCallEnding();
      await notify('peer-a');
      state.endOfCall();
      await notify('peer-a');
      state.promotePendingCallAttempt(
          state.setPendingRoom(_roomFixture('planning')));
      await notify('peer-a');
      expect(reads, 0);
      expect(state.isReceivingScreenshare, isFalse);
      expect(state.isSendingScreenshare, isFalse);
    });

    test(
        'independent decodes preserve the current identity and replace roles atomically',
        () async {
      final active = event(1, VideoRole.sender);
      var changes = 0;
      state.addListener(() => changes++);
      await deliver(active, active);
      await deliver(event(1, VideoRole.sender), event(1, VideoRole.sender));
      expect(changes, 1);
      expect(state.sendingScreenshareIdentity, same(active.identity));
      await deliver(event(1, VideoRole.sender, phase: VideoPhase.terminal),
          event(2, VideoRole.receiver));
      expect(state.isSendingScreenshare, isFalse);
      expect(state.isReceivingScreenshare, isTrue);
      state.endOfCall();
      expect(state.isReceivingScreenshare, isFalse);
    });

    test(
        'a pending snapshot of a replacement survives a stop for the old sender',
        () async {
      final old = event(1, VideoRole.sender);
      await deliver(old, old);
      final replacement = event(2, VideoRole.sender);
      final read = Completer<VideoLifecycleEvent?>();
      final pending = state.refreshVideoSession(
          ({required contact}) => read.future,
          notification: replacement);
      expect(state.stopSendingScreenshare(old.identity), isTrue);
      read.complete(replacement);
      await pending;
      expect(state.sendingScreenshareIdentity, same(replacement.identity));
    });

    test(
        'local stop suppresses pending and freshly decoded reads of only the stopped sender',
        () async {
      final active = event(1, VideoRole.sender);
      await deliver(active, active);
      final first = Completer<VideoLifecycleEvent?>();
      final pending = state.refreshVideoSession(
          ({required contact}) => first.future,
          notification: active);
      expect(state.stopSendingScreenshare(_videoIdentity('peer-a', 1)), isTrue);
      expect(state.isSendingScreenshare, isFalse);
      first.complete(event(1, VideoRole.sender));
      await pending;
      expect(state.isSendingScreenshare, isFalse);
      await deliver(active, event(1, VideoRole.sender));
      expect(state.isSendingScreenshare, isFalse);
      final replacement = event(2, VideoRole.sender);
      await deliver(active, replacement);
      expect(state.stopSendingScreenshare(active.identity), isFalse);
      expect(state.sendingScreenshareIdentity, same(replacement.identity));
    });
  });
}
