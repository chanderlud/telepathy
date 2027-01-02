import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:telepathy/core/calls/mobile_call.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/core/formatting.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';

enum CallLifecycle { idle, connecting, active, ending }

String _videoKey(VideoSessionIdentity identity) =>
    '${identity.peerId}/${identity.sessionId.field0.join(',')}';

class StateController extends ChangeNotifier {
  final MobileCall mobileCall = MobileCall();
  Contact? _activeContact;
  Room? _activeRoom;
  Contact? _pendingContact;
  Room? _pendingRoom;
  CallLifecycle _callLifecycle = CallLifecycle.idle;
  int? _callId;

  /// The number of the last call that left the screen.
  int _lastCallId = 0;
  StartOperation? _startOperation;
  bool _startRequestPending = false;

  /// Set from [beginCallEnding] until its caller reports the end of the call.
  bool _endOwed = false;

  String status = 'Inactive';
  bool _deafened = false;
  bool _muted = false;
  bool _roomWaiting = false;
  bool inAudioTest = false;
  bool _callEndedRecently = false;
  final Stopwatch _callTimer = Stopwatch();

  /// peerId, status
  final Map<String, SessionStatus> sessions = {};

  ManagerState _sessionManagerState = ManagerState.stopped;

  /// Live video sessions with the active direct-call peer, keyed by session.
  final Map<String, VideoLifecycleEvent> _videoSessions = {};
  final StreamController<VideoLifecycleEvent> _videoFailures =
      StreamController.broadcast();

  /// Terminal events for local shares that ended because of a failure or a
  /// rejection, so the UI can explain them.
  Stream<VideoLifecycleEvent> get videoFailures => _videoFailures.stream;

  VideoLifecycleEvent? _displaySession(VideoRole role) =>
      _videoSessions.values.where((event) => event.role == role).firstOrNull;

  /// The local display share, from its offer until it ends.
  VideoSessionIdentity? get sendingScreenshareIdentity =>
      _displaySession(VideoRole.sender)?.identity;
  bool get isSendingScreenshare => sendingScreenshareIdentity != null;
  bool get isReceivingScreenshare =>
      _displaySession(VideoRole.receiver)?.phase == VideoPhase.active;

  Contact? get activeContact => _activeContact;

  Room? get activeRoom => _activeRoom;

  Contact? get pendingContact => _pendingContact;

  Room? get pendingRoom => _pendingRoom;

  CallLifecycle get callLifecycle => _callLifecycle;

  bool get isCallActive => _activeContact != null || _activeRoom != null;

  /// The Peer IDs in the call or room on screen, connected or not.
  Iterable<String> get callPeerIds => <String>[
        for (final Contact? contact in <Contact?>[
          _activeContact,
          _pendingContact,
        ])
          if (contact != null) contact.peerId(),
        ...?_activeRoom?.peerIds,
        ...?_pendingRoom?.peerIds,
      ];

  /// True from the request for a call until the call has ended. It covers
  /// connecting, so that an early `CallEnded` from the backend is not dropped.
  bool get hasLiveCall =>
      _callLifecycle == CallLifecycle.connecting ||
      _callLifecycle == CallLifecycle.active ||
      _callLifecycle == CallLifecycle.ending;

  bool get isDeafened => _deafened;

  bool get isMuted => _muted;

  bool get callEndedRecently => _callEndedRecently;

  bool get blockAudioChanges => hasLiveCall || inAudioTest;

  ManagerState get sessionManagerState => _sessionManagerState;

  String get callDuration => formatTime(_callTimer.elapsed.inMilliseconds);

  void setActiveContact(Contact? contact) {
    if (contact != null && _callLifecycle == CallLifecycle.idle) {
      // The call ended before this promotion, so it must not come back.
      return;
    }
    _activeContact = contact;
    _pendingContact = null;
    _callLifecycle = contact != null ? CallLifecycle.active : _callLifecycle;
    notifyListeners();
  }

  void setActiveRoom(Room? room) {
    _activeRoom = room;
    _pendingRoom = null;
    _callLifecycle = room != null ? CallLifecycle.active : _callLifecycle;
    notifyListeners();
  }

  /// Call this before awaiting `Telepathy.startCall()`, whose events can arrive
  /// before it returns.
  void setPendingContact(Contact contact, [StartOperation? operation]) {
    _pendingContact = contact;
    _beginConnecting(operation);
  }

  /// Call this before awaiting `Telepathy.joinRoom()`, whose events can arrive
  /// before it returns.
  void setPendingRoom(Room room, [StartOperation? operation]) {
    _pendingRoom = room;
    _beginConnecting(operation);
  }

  /// Shows the call [callId] from [contact] as connecting, once the backend took
  /// the user's answer to its prompt.
  void setAcceptedCall(Contact contact, int callId) {
    _pendingContact = contact;
    status = 'Connecting';
    _beginConnecting(null);
    _callId = callId;
  }

  void _beginConnecting(StartOperation? operation) {
    _forgetCall();
    _callLifecycle = CallLifecycle.connecting;
    _startOperation = operation;
    _startRequestPending = operation != null;
    notifyListeners();
  }

  /// The backend's number for the call or room on screen. A call the user
  /// starts has none until its request returns or its first event arrives.
  int? get callId => _callId;

  /// Whether the backend's event about [callId] is for the call on screen.
  ///
  /// The first event of a call the user started can arrive before the request
  /// returns its number, so the number is taken from the event. Numbers only go
  /// up, which tells the call apart from an earlier one.
  bool takesEventOf(int callId) {
    if (!hasLiveCall) return false;
    if (_callId == null && callId > _lastCallId) _callId = callId;
    return _callId == callId;
  }

  void _forgetCall() {
    _lastCallId = _callId ?? _lastCallId;
    _callId = null;
  }

  /// Makes the pending contact or room the active one. Returns false when no
  /// call is connecting.
  bool promotePendingCall({bool waitingForPeers = false}) {
    if (_callLifecycle != CallLifecycle.connecting) return false;

    final contact = _pendingContact;
    final room = _pendingRoom;
    if (contact == null && room == null) {
      return false;
    }

    _activeContact = contact;
    _activeRoom = room;
    _pendingContact = null;
    _pendingRoom = null;
    _callLifecycle = CallLifecycle.active;
    _callTimer.start();
    setStatus(waitingForPeers ? 'Waiting for peers' : 'Active');
    return true;
  }

  /// Returns whether to play the connected sound, which stays silent while the
  /// call is ending.
  bool handleConnectedEvent() {
    switch (_callLifecycle) {
      case CallLifecycle.idle:
      case CallLifecycle.ending:
        return false;
      case CallLifecycle.connecting:
        return promotePendingCall();
      case CallLifecycle.active:
        // A `Waiting` event can have made the room active already, and left
        // `Waiting for peers` as the status.
        setStatus('Active');
        return true;
    }
  }

  void handleWaitingEvent() {
    if (_pendingRoom != null) {
      promotePendingCall(waitingForPeers: true);
    } else if (_activeRoom != null && _callLifecycle == CallLifecycle.active) {
      setStatus('Waiting for peers');
    }
  }

  bool get isStartRequestPending => _startRequestPending;

  /// The call stays on screen until its start request has settled.
  void cancelCurrentStartOperation() {
    _startOperation?.cancel();
  }

  /// Settles the pending start request, which returned [callId], or null when
  /// it started nothing. A cancelled start stays in `ending` until then,
  /// because the backend can still acquire the call.
  void settleStart(int? callId) {
    if (!_startRequestPending) return;
    _startOperation = null;
    _startRequestPending = false;
    _callId ??= callId;
    // A cancelled start can settle before the hang-up or block that cancelled
    // it. Ending the call here would let that one end the next call later.
    if (_endOwed) return;
    if (callId == null || _callLifecycle == CallLifecycle.ending) {
      endOfCall();
    }
  }

  void clearPending() {
    if (_pendingContact != null || _pendingRoom != null) {
      _pendingContact = null;
      _pendingRoom = null;
      notifyListeners();
    }
  }

  /// Hangs up the call or room on screen. Returns false when none is live or
  /// it is ending already.
  Future<bool> hangUp(Telepathy telepathy) async {
    outgoingSoundHandle?.cancel();
    cancelCurrentStartOperation();
    if (!beginCallEnding()) return false;
    try {
      await telepathy.endCall(callId: callId);
    } finally {
      endOfCall();
    }
    return true;
  }

  /// Starts local teardown without reopening backend-mutating controls. A
  /// caller that gets true calls [endOfCall] once the backend has ended the
  /// call.
  bool beginCallEnding() {
    if (_callLifecycle == CallLifecycle.idle ||
        _callLifecycle == CallLifecycle.ending) {
      return false;
    }
    _callLifecycle = CallLifecycle.ending;
    _endOwed = true;
    mobileCall.cancelStart();
    _clearVideoSession();
    notifyListeners();
    return true;
  }

  void setStatus(String status) {
    this.status = status;
    _roomWaiting = status == 'Waiting for peers';

    if (status == 'Inactive') {
      _clearVideoSession();
      _activeContact = null;
      _activeRoom = null;
      _pendingContact = null;
      _pendingRoom = null;
      if (!_startRequestPending) {
        _forgetCall();
        _startOperation = null;
      }
      _callLifecycle =
          _startRequestPending ? CallLifecycle.ending : CallLifecycle.idle;
      _callTimer.stop();
      _callTimer.reset();
    } else if (status == 'Active') {
      _callLifecycle = CallLifecycle.active;
      _callTimer.start();
    }

    _publishCallActivity();
    notifyListeners();
  }

  void setSessionManager(ManagerState state) {
    _sessionManagerState = state;
    if (state != ManagerState.active) {
      sessions.clear();
    }
    notifyListeners();
  }

  bool isActiveContact(Contact contact) {
    return _activeContact?.id() == contact.id();
  }

  bool isActiveRoom(Room room) {
    return _activeRoom?.id == room.id;
  }

  void roomJoin(String peerId) {
    _activeRoom?.online.add(peerId);
    _roomWaiting = false;
    _publishCallActivity();
    notifyListeners();
  }

  void roomLeave(String peerId) {
    final room = _activeRoom;
    if (room != null && room.online.remove(peerId)) {
      _roomWaiting = room.online.isEmpty;
    }
    _publishCallActivity();
    notifyListeners();
  }

  bool isOnlineContact(Contact contact) {
    return sessionStatus(contact).runtimeType == SessionStatus_Connected;
  }

  void updateSession((String peerId, SessionStatus status) record) {
    sessions[record.$1] = record.$2;
    _publishCallActivity();
    notifyListeners();
  }

  SessionStatus sessionStatus(Contact contact) {
    return sessions[contact.peerId()] ?? const SessionStatus.unknown();
  }

  void deafen() {
    _deafened = !_deafened;
    _muted = _deafened;
    _publishCallActivity();
    notifyListeners();
  }

  void mute() {
    _muted = !_muted;
    _publishCallActivity();
    notifyListeners();
  }

  void setInAudioTest(bool active) {
    inAudioTest = active;
    // The backend takes calls again before the end of the test gets here.
    if (!hasLiveCall) status = inAudioTest ? 'In Audio Test' : 'Inactive';

    notifyListeners();
  }

  /// Runs [audioTest], unless a call started while the microphone was asked
  /// for. The backend takes calls again once the future completes.
  Future<void> runAudioTest(Future<void> Function() audioTest) async {
    if (hasLiveCall) return;
    setInAudioTest(true);

    try {
      await audioTest();
    } finally {
      setInAudioTest(false);
    }
  }

  void disableCallsTemporarily() {
    _callEndedRecently = true;

    Timer(const Duration(seconds: 1), () {
      _callEndedRecently = false;
    });
  }

  /// Tracks the sessions of the active direct call. Each session ends with
  /// exactly one terminal event.
  void videoLifecycle(VideoLifecycleEvent event) {
    if (event.source != VideoSource.display) return;
    final key = _videoKey(event.identity);
    if (event.phase == VideoPhase.terminal) {
      if (_videoSessions.remove(key) == null) return;
      final reason = event.terminalReason;
      if (event.role == VideoRole.sender &&
          (reason == VideoTerminalReason.rejected ||
              reason == VideoTerminalReason.failed ||
              reason == VideoTerminalReason.transportEnded)) {
        _videoFailures.add(event);
      }
      notifyListeners();
      return;
    }
    if (_callLifecycle != CallLifecycle.active ||
        _activeRoom != null ||
        _activeContact?.peerId() != event.identity.peerId) {
      return;
    }
    _videoSessions[key] = event;
    notifyListeners();
  }

  void _clearVideoSession() {
    _videoSessions.clear();
  }

  void _publishCallActivity() {
    if (!mobileCall.canPublishActivity ||
        _callLifecycle != CallLifecycle.active) {
      return;
    }
    final contact = _activeContact;
    final name = _activeRoom?.nickname ?? contact?.nickname();
    if (name == null) return;
    final session = contact == null ? null : sessionStatus(contact);
    mobileCall.publishActivity(
      name: name,
      room: _activeRoom != null,
      muted: _muted,
      deafened: _deafened,
      reconnecting: session is SessionStatus_Connecting ||
          session is SessionStatus_Inactive,
      waiting: _activeRoom != null && _roomWaiting,
    );
  }

  @override
  void dispose() {
    mobileCall.stop();
    unawaited(_videoFailures.close());
    super.dispose();
  }

  void endOfCall() {
    mobileCall.stop();
    _endOwed = false;
    _activeRoom?.online.clear();
    _activeContact = null;
    _activeRoom = null;
    _callTimer.stop();
    _callTimer.reset();
    _clearVideoSession();

    if (_startRequestPending) {
      // The cancellation handle must stay with the request that can still
      // acquire the call, so the rest waits for [settleStart].
      status = 'Ending';
      _callLifecycle = CallLifecycle.ending;
      notifyListeners();
      return;
    }

    _pendingContact = null;
    _pendingRoom = null;
    _forgetCall();
    _startOperation = null;
    status = 'Inactive';
    _callLifecycle = CallLifecycle.idle;
    disableCallsTemporarily();
    notifyListeners();
  }
}

class PeriodicNotifier extends ChangeNotifier {
  Timer? _timer;

  PeriodicNotifier() {
    _timer = Timer.periodic(const Duration(seconds: 1), (timer) {
      notifyListeners();
    });
  }

  @override
  void dispose() {
    _timer?.cancel();
    _timer = null;
    super.dispose();
  }
}
