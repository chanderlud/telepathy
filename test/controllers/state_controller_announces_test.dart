import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/models/room.dart';

import '../support/fake_contact.dart';
import '../support/scripted_backend.dart';

final FakeContact _zoe =
    FakeContact(id: 'peer-zoë', contactNickname: 'Zoë Okafor');
final FakeContact _luis =
    FakeContact(id: 'peer-luis', contactNickname: 'Luis Peña');

Room _room() => Room(
    id: 'room-retro',
    peerIds: <String>['peer-zoë', 'peer-luis'],
    nickname: 'Friday Retro');

VideoLifecycleEvent _share(
  String peerId,
  VideoPhase phase, {
  VideoRole role = VideoRole.sender,
  VideoSource source = VideoSource.display,
  int session = 1,
}) =>
    VideoLifecycleEvent(
      identity: VideoSessionIdentity(
        peerId: peerId,
        sessionId: VideoSessionId(
          field0: U8Array16(Uint8List.fromList(List<int>.filled(16, session))),
        ),
      ),
      role: role,
      source: source,
      phase: phase,
    );

/// What the screens rely on beyond the lifecycle itself: every change is
/// announced, and each way a call leaves the screen leaves nothing behind.
void main() {
  late StateController state;
  late int notifications;

  setUp(() {
    state = StateController();
    notifications = 0;
    state.addListener(() => notifications++);
  });
  tearDown(() => state.dispose());

  /// Runs [change] and returns how often it was announced.
  int announced(void Function() change) {
    final int before = notifications;
    change();
    return notifications - before;
  }

  test('a contact is only made active while its call is on screen', () {
    state.setActiveContact(_zoe);
    expect(state.activeContact, isNull, reason: 'no call was placed');
    expect(state.callLifecycle, CallLifecycle.idle);

    state.setPendingContact(_zoe);
    expect(announced(() => state.setActiveContact(_zoe)), 1);
    expect(state.activeContact, same(_zoe));
    expect(state.pendingContact, isNull);
    expect(state.callLifecycle, CallLifecycle.active);
    expect(state.isActiveContact(_zoe), isTrue);
    expect(state.isActiveContact(_luis), isFalse);

    expect(announced(() => state.setActiveContact(null)), 1);
    expect(state.activeContact, isNull);
    expect(state.callLifecycle, CallLifecycle.active,
        reason: 'clearing the contact does not end the call');
  });

  test('a room is made active, announced, and no longer pending', () {
    final Room room = _room();
    state.setPendingRoom(room);

    expect(announced(() => state.setActiveRoom(room)), 1);

    expect(state.activeRoom, same(room));
    expect(state.pendingRoom, isNull);
    expect(state.callLifecycle, CallLifecycle.active);
    expect(state.isActiveRoom(room), isTrue);
    expect(state.isActiveRoom(Room(id: 'other', peerIds: [], nickname: 'x')),
        isFalse);
  });

  test('an accepted call shows as connecting under its number', () {
    expect(announced(() => state.setAcceptedCall(_zoe, 7)), 1);

    expect(state.status, 'Connecting');
    expect(state.callLifecycle, CallLifecycle.connecting);
    expect(state.pendingContact, same(_zoe));
    expect(state.callId, 7);
    expect(state.isStartRequestPending, isFalse);
  });

  test(
      'the first call of a session takes its events, and a call placed over '
      'another forgets the earlier one', () {
    state.setPendingContact(_zoe);
    expect(state.takesEventOf(1), isTrue, reason: 'call numbers start at 1');
    expect(state.callId, 1);

    // Placed without the first call having ended on screen.
    state.setPendingContact(_luis);
    expect(state.callId, isNull);
    expect(state.takesEventOf(1), isFalse,
        reason: 'an event of the call that was replaced');
    expect(state.takesEventOf(2), isTrue);
  });

  test('only a connecting call with a target can be promoted', () {
    expect(state.promotePendingCall(), isFalse, reason: 'idle');

    state.setPendingContact(_zoe);
    state.clearPending();
    expect(state.promotePendingCall(), isFalse, reason: 'nobody to promote');
    expect(state.callLifecycle, CallLifecycle.connecting);

    state.setPendingContact(_zoe);
    expect(announced(() => expect(state.promotePendingCall(), isTrue)), 1);
    expect(state.status, 'Active');
    expect(state.promotePendingCall(), isFalse, reason: 'already active');
    expect(state.activeContact, same(_zoe));
  });

  test('the pending target can be dropped, which is announced once', () {
    expect(announced(state.clearPending), 0, reason: 'nothing was pending');

    state.setPendingContact(_zoe);
    expect(announced(state.clearPending), 1);
    expect(state.pendingContact, isNull);

    state.setPendingRoom(_room());
    expect(announced(state.clearPending), 1);
    expect(state.pendingRoom, isNull);
  });

  test('a call counts its time from the moment it is active until it ends',
      () async {
    state.setPendingContact(_zoe);
    expect(state.callDuration, '00:00:00');
    state.promotePendingCall();
    while (state.callDuration == '00:00:00') {
      await Future<void>.delayed(const Duration(milliseconds: 50));
    }
    expect(state.callDuration, '00:00:01');

    state.endOfCall();
    expect(state.callDuration, '00:00:00');
    await Future<void>.delayed(const Duration(milliseconds: 1100));
    expect(state.callDuration, '00:00:00', reason: 'the clock stopped');
  });

  test(
      'a status from the backend is shown, and Active and Inactive also '
      'move the call', () async {
    state.setPendingContact(_zoe);
    expect(announced(() => state.setStatus('Waiting for peers')), 1);
    expect(state.status, 'Waiting for peers');
    expect(state.callLifecycle, CallLifecycle.connecting);

    expect(announced(() => state.setStatus('Active')), 1);
    expect(state.callLifecycle, CallLifecycle.active);
    while (state.callDuration == '00:00:00') {
      await Future<void>.delayed(const Duration(milliseconds: 50));
    }

    state.setActiveContact(_zoe);
    state.videoLifecycle(_share(_zoe.peerId(), VideoPhase.active));
    expect(state.isSendingScreenshare, isTrue);

    expect(announced(() => state.setStatus('Inactive')), 1);
    expect(state.callLifecycle, CallLifecycle.idle);
    expect(state.activeContact, isNull);
    expect(state.pendingContact, isNull);
    expect(state.isSendingScreenshare, isFalse);
    expect(state.callDuration, '00:00:00');
    expect(state.callId, isNull);
  });

  test('Inactive during a start request waits for the request to settle', () {
    final FakeStartOperation operation = FakeStartOperation();
    state.setPendingRoom(_room(), operation);
    state.setActiveRoom(state.pendingRoom);

    state.setStatus('Inactive');
    expect(state.callLifecycle, CallLifecycle.ending);
    expect(state.activeRoom, isNull);
    expect(state.pendingRoom, isNull);
    state.cancelCurrentStartOperation();
    expect(operation.cancelled, isTrue,
        reason: 'the request can still be cancelled');

    state.settleStart(9);
    expect(state.callLifecycle, CallLifecycle.idle);
  });

  test('a start request settles once', () {
    final FakeStartOperation operation = FakeStartOperation();
    state.setPendingContact(_zoe, operation);
    state.settleStart(7);
    expect(state.callLifecycle, CallLifecycle.connecting);
    expect(state.callId, 7);

    state.settleStart(null);
    expect(state.callLifecycle, CallLifecycle.connecting,
        reason: 'a second answer is not about this call');
    state.cancelCurrentStartOperation();
    expect(operation.cancelled, isFalse,
        reason: 'a settled request is no longer cancelled');
  });

  test('a call that ends while its start request is out shows as ending', () {
    state.setPendingContact(_zoe, FakeStartOperation());

    expect(announced(state.endOfCall), 1);
    expect(state.status, 'Ending');
    expect(state.callLifecycle, CallLifecycle.ending);
    expect(state.pendingContact, same(_zoe),
        reason: 'its row keeps the control that cancels the request');

    state.settleStart(null);
    expect(state.status, 'Inactive');
    expect(state.callLifecycle, CallLifecycle.idle);
    expect(state.pendingContact, isNull);
  });

  test('a start that settles during a hang-up or block leaves the end to it',
      () {
    state.setPendingContact(_zoe, FakeStartOperation());
    expect(state.beginCallEnding(), isTrue);

    state.settleStart(null);
    expect(state.callLifecycle, CallLifecycle.ending,
        reason: 'a call started now would be ended by the hang-up in flight');
    expect(state.pendingContact, same(_zoe));

    state.endOfCall();
    expect(state.callLifecycle, CallLifecycle.idle);
    expect(state.pendingContact, isNull);
  });

  test('the stream of failed shares ends with the controller', () async {
    final StateController disposed = StateController();
    final Future<List<VideoLifecycleEvent>> failures =
        disposed.videoFailures.toList();

    disposed.dispose();

    expect(await failures, isEmpty);
  });

  test('ending starts once, is announced, and drops the shares of the call',
      () {
    expect(state.beginCallEnding(), isFalse, reason: 'no call');
    expect(notifications, 0);

    state.setPendingContact(_zoe);
    state.promotePendingCall();
    state.videoLifecycle(_share(_zoe.peerId(), VideoPhase.active));
    expect(state.isSendingScreenshare, isTrue);

    expect(announced(() => expect(state.beginCallEnding(), isTrue)), 1);
    expect(state.callLifecycle, CallLifecycle.ending);
    expect(state.isSendingScreenshare, isFalse);
    expect(announced(() => expect(state.beginCallEnding(), isFalse)), 0);
  });

  test('a connected event for an active room corrects the status', () {
    state.setPendingRoom(_room());
    state.promotePendingCall();
    state.setStatus('Waiting for peers');

    expect(announced(() => expect(state.handleConnectedEvent(), isTrue)), 1);
    expect(state.status, 'Active');
  });

  test('members of the active room come and go, and each is announced', () {
    final Room room = _room();
    expect(announced(() => state.roomJoin('peer-zoë')), 1,
        reason: 'announced even with no room, as before');
    state.setPendingRoom(room);
    state.promotePendingCall();

    expect(announced(() => state.roomJoin('peer-zoë')), 1);
    expect(announced(() => state.roomJoin('peer-zoë')), 1);
    expect(room.online, <String>{'peer-zoë'},
        reason: 'a member who reconnects is listed once');
    expect(announced(() => state.roomLeave('peer-zoë')), 1);
    expect(room.online, isEmpty);

    state.roomJoin('peer-luis');
    state.endOfCall();
    expect(room.online, isEmpty, reason: 'nobody is listed after the call');
  });

  test('session states are kept by peer until the manager stops', () {
    expect(state.sessionStatus(_zoe), const SessionStatus.unknown());
    expect(state.isOnlineContact(_zoe), isFalse);

    expect(
        announced(() => state.updateSession((
              _zoe.peerId(),
              const SessionStatus.connected(
                  relayed: false, remoteAddress: '203.0.113.7:41000')
            ))),
        1);
    state.updateSession((_luis.peerId(), const SessionStatus.connecting()));
    expect(state.isOnlineContact(_zoe), isTrue);
    expect(state.isOnlineContact(_luis), isFalse);

    expect(announced(() => state.setSessionManager(ManagerState.active)), 1);
    expect(state.sessionManagerState, ManagerState.active);
    expect(state.sessions, hasLength(2));

    for (final ManagerState stopped in <ManagerState>[
      ManagerState.starting,
      ManagerState.failed,
      ManagerState.stopped,
    ]) {
      state.updateSession((_zoe.peerId(), const SessionStatus.connecting()));
      expect(announced(() => state.setSessionManager(stopped)), 1);
      expect(state.sessions, isEmpty, reason: stopped.name);
      expect(state.sessionManagerState, stopped);
    }
  });

  test('mute and deafen are announced, and deafen also mutes', () {
    expect(announced(state.mute), 1);
    expect(state.isMuted, isTrue);
    expect(announced(state.mute), 1);
    expect(state.isMuted, isFalse);

    expect(announced(state.deafen), 1);
    expect((state.isDeafened, state.isMuted), (true, true));
    expect(announced(state.deafen), 1);
    expect((state.isDeafened, state.isMuted), (false, false));
  });

  test('an audio test blocks audio changes and names itself', () {
    expect(state.blockAudioChanges, isFalse);
    expect(announced(() => state.setInAudioTest(true)), 1);
    expect(state.status, 'In Audio Test');
    expect(state.blockAudioChanges, isTrue);
    expect(announced(() => state.setInAudioTest(false)), 1);
    expect(state.status, 'Inactive');
    expect(state.blockAudioChanges, isFalse);

    state.setPendingContact(_zoe);
    expect(state.blockAudioChanges, isTrue, reason: 'a call is being placed');
  });

  test('a call that ended blocks the next one for a second', () async {
    state.setPendingContact(_zoe);
    expect(state.callEndedRecently, isFalse);
    state.endOfCall();
    expect(state.callEndedRecently, isTrue);
    while (state.callEndedRecently) {
      await Future<void>.delayed(const Duration(milliseconds: 50));
    }
  });

  group('shares', () {
    setUp(() {
      state.setPendingContact(_zoe);
      state.promotePendingCall();
    });

    test('other than of the display are not tracked', () {
      for (final VideoSource source in VideoSource.values) {
        if (source == VideoSource.display) continue;
        expect(
            announced(() => state.videoLifecycle(
                _share(_zoe.peerId(), VideoPhase.active, source: source))),
            0,
            reason: source.name);
      }
      expect(state.isSendingScreenshare, isFalse);
    });

    test('are announced when they start and when they end, and only then', () {
      expect(
          announced(() =>
              state.videoLifecycle(_share(_zoe.peerId(), VideoPhase.active))),
          1);
      expect(state.isSendingScreenshare, isTrue);
      expect(state.isReceivingScreenshare, isFalse);

      expect(
          announced(() => state.videoLifecycle(
              _share(_zoe.peerId(), VideoPhase.terminal, session: 2))),
          0,
          reason: 'the end of a share that was never tracked');
      expect(
          announced(() =>
              state.videoLifecycle(_share(_zoe.peerId(), VideoPhase.terminal))),
          1);
      expect(state.isSendingScreenshare, isFalse);
    });

    test('from the peer count as received once they are active', () {
      for (final VideoPhase phase in VideoPhase.values) {
        if (phase == VideoPhase.terminal) continue;
        state.videoLifecycle(
            _share(_zoe.peerId(), phase, role: VideoRole.receiver));
        expect(state.isReceivingScreenshare, phase == VideoPhase.active,
            reason: phase.name);
        expect(state.isSendingScreenshare, isFalse);
      }
    });
  });
}
