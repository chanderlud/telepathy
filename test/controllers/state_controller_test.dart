import 'dart:async';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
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
  VideoTerminalReason? reason,
}) =>
    VideoLifecycleEvent(
      identity: identity,
      role: role,
      source: VideoSource.display,
      phase: phase,
      terminalReason: reason,
    );

class _Operation extends Fake implements StartOperation {}

void _activateVideoCall(StateController controller) {
  controller
    ..setPendingContact(
      FakeContact(id: 'peer-a', contactNickname: 'Alice Ng'),
    )
    ..promotePendingCall();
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

    test('promoting a pending room clears the pending slot', () {
      final controller = StateController();
      final room = _roomFixture('room-2');
      controller.setPendingRoom(room);
      controller.promotePendingCall();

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
        'a room member who reconnects is listed once and is gone after '
        'leaving', () {
      final controller = StateController();
      final room = _roomFixture('reconnect');
      controller.setActiveRoom(room);

      // The new connection joins before the old one is reported gone.
      controller.roomJoin('peer-ada');
      controller.roomJoin('peer-grace');
      controller.roomJoin('peer-ada');
      expect(room.online, <String>['peer-ada', 'peer-grace']);

      controller.roomLeave('peer-ada');
      expect(room.online, <String>['peer-grace']);
    });

    test(
        'fast backend Connected during outgoing setup promotes lifecycle '
        'to active and clears the pending slot', () {
      final controller = StateController();
      controller.setStatus('Connecting');
      final room = _roomFixture('connects-fast');
      controller.setPendingRoom(room);

      // Production handler invoked by `main.dart`'s `callState()` switch.
      final accepted = controller.handleConnectedEvent();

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
      // was discarded because `promotePendingCall` returned false on
      // the already-active lifecycle. The stale `Waiting for peers` status
      // lingered and the connected sound was suppressed.
      final controller = StateController();
      controller.setStatus('Connecting');
      final room = _roomFixture('waiting-then-connected');
      controller.setPendingRoom(room);

      // `main.dart`'s `callState()` promotes the room on `Waiting` so the
      // call controls render, then surfaces the waiting status. Both calls
      // are production handlers exercised verbatim here.
      controller.promotePendingCall();
      controller.setStatus('Waiting for peers');

      expect(controller.callLifecycle, CallLifecycle.active);
      expect(controller.status, 'Waiting for peers');
      expect(controller.activeRoom, same(room));

      // Production handler invoked when the `Connected` event arrives. Must
      // NOT be rejected just because the room is already active after the
      // earlier `Waiting` promotion.
      final accepted = controller.handleConnectedEvent();

      expect(accepted, isTrue,
          reason:
              'connected path must run for an already-active room after Waiting');
      expect(controller.callLifecycle, CallLifecycle.active);
      expect(controller.status, 'Active',
          reason: 'stale Waiting-for-peers label must be cleared');
      expect(controller.activeRoom, same(room));
    });

    test('Connected is rejected in idle and ending lifetimes', () {
      final controller = StateController();
      controller.setPendingRoom(_roomFixture('idle-reject'));
      // Move to active then explicitly to ending without going through the
      // connected handler.
      controller.promotePendingCall();
      controller.beginCallEnding();
      expect(controller.callLifecycle, CallLifecycle.ending);

      expect(controller.handleConnectedEvent(), isFalse,
          reason: 'ending lifecycle must reject a trailing Connected');
      expect(controller.callLifecycle, CallLifecycle.ending);

      controller.endOfCall();
      expect(controller.callLifecycle, CallLifecycle.idle);
      expect(controller.handleConnectedEvent(), isFalse,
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
      controller.promotePendingCall();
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
      // callback's promotion must find nothing to promote so the call
      // does not come back.
      final controller = StateController();
      final contact = FakeContact(
        id: 'fast-end-race',
        contactNickname: 'Race Target',
      );

      controller.setStatus('Connecting');
      controller.setPendingContact(contact);
      expect(controller.hasLiveCall, isTrue,
          reason: 'gate must be open while we are negotiating');

      // Production handler: `endOfCall()` is what `main.dart` invokes once
      // the gate observes the `CallEnded` event.
      controller.endOfCall();

      final promoted = controller.promotePendingCall();
      expect(promoted, isFalse,
          reason:
              'promote must refuse after a racing endOfCall cleared the lifecycle');
      expect(controller.callLifecycle, CallLifecycle.idle,
          reason: 'lifecycle must stay idle after the racing endOfCall');
      expect(controller.hasLiveCall, isFalse, reason: 'gate must stay closed');
      expect(controller.pendingContact, isNull,
          reason: 'pending slot must be cleared');
    });

    test('events of an earlier call do not reach the one being placed', () {
      final controller = StateController();
      controller.setAcceptedCall(
          FakeContact(id: 'first', contactNickname: 'Inês Álvarez'), 4);
      controller.endOfCall();
      controller.setPendingRoom(_roomFixture('second'));

      expect(controller.takesEventOf(4), isFalse);
      expect(controller.callId, isNull);

      expect(controller.takesEventOf(5), isTrue,
          reason: 'the first event can arrive before the request returns');
      expect(controller.callId, 5);
      expect(controller.takesEventOf(6), isFalse);
      expect(controller.takesEventOf(4), isFalse);
    });

    test('a start that returned nothing takes the call off the screen', () {
      final controller = StateController();
      controller.setPendingRoom(_roomFixture('cancelled'), _Operation());

      controller.settleStart(null);

      expect(controller.callLifecycle, CallLifecycle.idle);
      expect(controller.pendingRoom, isNull);
    });

    test('a call that ends before its start request returns is not shown again',
        () {
      final controller = StateController();
      controller.setPendingRoom(_roomFixture('ends-fast'), _Operation());
      expect(controller.takesEventOf(3), isTrue);
      controller.endOfCall();
      expect(controller.callLifecycle, CallLifecycle.ending,
          reason: 'the next call waits for the request');

      controller.settleStart(3);

      expect(controller.callLifecycle, CallLifecycle.idle);
      controller.setPendingRoom(_roomFixture('next'));
      expect(controller.takesEventOf(3), isFalse);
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

    test('ending keeps backend-mutating controls blocked until confirmation',
        () {
      final controller = StateController();
      controller.setPendingRoom(_roomFixture('ending'));
      controller.promotePendingCall();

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
            {VideoPhase phase = VideoPhase.active,
            VideoTerminalReason? reason,
            String peer = 'peer-a'}) =>
        _videoEvent(
            identity: _videoIdentity(peer, id),
            role: role,
            phase: phase,
            reason: reason);

    test('tracks a local share and an incoming share at the same time', () {
      final local = event(1, VideoRole.sender, phase: VideoPhase.offering);
      state.videoLifecycle(local);
      expect(state.sendingScreenshareIdentity, local.identity,
          reason: 'an offer can be cancelled before the peer answers');

      state.videoLifecycle(event(2, VideoRole.receiver));
      state.videoLifecycle(event(1, VideoRole.sender));

      expect(state.isSendingScreenshare, isTrue);
      expect(state.isReceivingScreenshare, isTrue);
    });

    test('a terminal event removes only its own session', () {
      state.videoLifecycle(event(1, VideoRole.sender));
      state.videoLifecycle(event(2, VideoRole.receiver));
      var changes = 0;
      state.addListener(() => changes++);

      state.videoLifecycle(event(2, VideoRole.receiver,
          phase: VideoPhase.terminal, reason: VideoTerminalReason.stopped));
      state.videoLifecycle(event(2, VideoRole.receiver,
          phase: VideoPhase.terminal, reason: VideoTerminalReason.stopped));

      expect(state.isReceivingScreenshare, isFalse);
      expect(state.isSendingScreenshare, isTrue);
      expect(changes, 1, reason: 'a repeated terminal is ignored');
    });

    test('ignores events for other peers, rooms, and inactive calls', () {
      state.videoLifecycle(event(1, VideoRole.receiver, peer: 'peer-b'));
      expect(state.isReceivingScreenshare, isFalse);

      state.beginCallEnding();
      state.videoLifecycle(event(2, VideoRole.receiver));
      expect(state.isReceivingScreenshare, isFalse);

      state.endOfCall();
      state
        ..setPendingRoom(_roomFixture('planning'))
        ..promotePendingCall();
      state.videoLifecycle(event(3, VideoRole.sender));
      expect(state.isSendingScreenshare, isFalse);
    });

    test('reports local shares that end in rejection or failure', () async {
      final reported = <VideoTerminalReason?>[];
      final subscription = state.videoFailures
          .listen((ended) => reported.add(ended.terminalReason));
      addTearDown(subscription.cancel);
      for (final (id, role, reason) in [
        (1, VideoRole.sender, VideoTerminalReason.rejected),
        (2, VideoRole.sender, VideoTerminalReason.failed),
        (3, VideoRole.sender, VideoTerminalReason.transportEnded),
        (4, VideoRole.sender, VideoTerminalReason.stopped),
        (5, VideoRole.sender, VideoTerminalReason.teardown),
        (6, VideoRole.receiver, VideoTerminalReason.failed),
      ]) {
        state.videoLifecycle(event(id, role, phase: VideoPhase.starting));
        state.videoLifecycle(
            event(id, role, phase: VideoPhase.terminal, reason: reason));
      }
      await Future<void>.delayed(Duration.zero);

      expect(reported, [
        VideoTerminalReason.rejected,
        VideoTerminalReason.failed,
        VideoTerminalReason.transportEnded,
      ]);
    });

    test('ending the call clears shares and ignores their late terminals',
        () async {
      final reported = <VideoLifecycleEvent>[];
      final subscription = state.videoFailures.listen(reported.add);
      addTearDown(subscription.cancel);
      state.videoLifecycle(event(1, VideoRole.sender));
      state.videoLifecycle(event(2, VideoRole.receiver));

      final contact = state.activeContact!;
      state.endOfCall();
      state
        ..setPendingContact(contact)
        ..promotePendingCall();
      state.videoLifecycle(event(1, VideoRole.sender,
          phase: VideoPhase.terminal, reason: VideoTerminalReason.failed));
      await Future<void>.delayed(Duration.zero);

      expect(state.isSendingScreenshare, isFalse);
      expect(state.isReceivingScreenshare, isFalse);
      expect(reported, isEmpty);
    });
  });
}
