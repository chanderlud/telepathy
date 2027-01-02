import 'dart:async';

import 'package:telepathy/app/app.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/calls/call_actions.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/calls/incoming_call.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/core/files/asset_loader.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/widgets/dialogs.dart';
import 'package:telepathy/core/calls/unseen_call.dart';

/// Brings the backend's events to the screen.
class CoreEventHandler {
  CoreEventHandler({
    required this.profilesController,
    required this.stateController,
    required this.statisticsController,
    required this.chatStateController,
    required this.soundPlayer,
  });

  final ProfilesController profilesController;
  final StateController stateController;
  final StatisticsController statisticsController;
  final ChatStateController chatStateController;
  final SoundPlayer soundPlayer;

  /// The backend that sends the events. It is set right after the backend was created,
  /// because creating it takes [handle].
  late final Telepathy telepathy;

  /// The prompts whose dialog waits for the backend to end them.
  final Map<int, Completer<void>> _promptClosed = <int, Completer<void>>{};

  /// Asks the user to answer a call.
  Future<void> _incomingCall(IncomingCall call) async {
    final Completer<void> closed =
        _promptClosed[call.promptId] = Completer<void>();
    bool prepared = false;
    Contact? contact;
    try {
      contact = profilesController.contactWithPeerId(call.peerId);

      if (stateController.hasLiveCall) {
        return;
      } else if (contact == null) {
        DebugConsole.warn('contact is null');
        return;
      }

      FlutterSoundHandle? handle = await playIncomingRingtone(
        player: soundPlayer,
        customRingtone: call.ringtone,
      );

      try {
        if (navigatorKey.currentState == null ||
            !navigatorKey.currentState!.mounted) {
          return;
        }

        final accepted = await confirmIncomingCall(
          navigatorKey.currentState!.context,
          contact,
          closed.future,
          stopRinging: () => handle?.cancel(),
        );
        if (!accepted || closed.isCompleted || stateController.hasLiveCall) {
          return;
        }
        try {
          // The answer to an offer that ends must not wait for the service.
          prepared = await Future.any([
            startMobileCall(
              stateController: stateController,
              telepathy: telepathy,
              player: soundPlayer,
            ),
            closed.future.then((_) => false),
          ]);
          if (closed.isCompleted) stateController.mobileCall.cancelStart();
        } on DartError catch (error) {
          final context = navigatorKey.currentContext;
          if (!closed.isCompleted && context != null && context.mounted) {
            showErrorDialog(context, 'Call failed', error.message);
          }
        }
      } finally {
        handle?.cancel();
      }
    } finally {
      _promptClosed.remove(call.promptId);
      // Answer and publish the call in one turn, before its first event.
      final accept =
          prepared && !closed.isCompleted && !stateController.hasLiveCall;
      bool open = false;
      try {
        open = telepathy.answerCall(promptId: call.promptId, accept: accept);
        if (accept && open && contact != null) {
          stateController.setAcceptedCall(contact, call.promptId);
        }
      } finally {
        if (prepared && !(accept && open)) stateController.mobileCall.stop();
      }
    }
  }

  /// Closes the prompt of an offer that ended.
  void _incomingCallClosed(int promptId) {
    final Completer<void>? closed = _promptClosed[promptId];
    // The offer stays listed until its prompt has closed, so the backend can
    // report its end again meanwhile.
    if (closed != null && !closed.isCompleted) closed.complete();
  }

  Future<void> _callState(int callId, CallState state) async {
    if (await isForUnseenCall(callId, state,
        stateController: stateController, telepathy: telepathy)) {
      return;
    }

    outgoingSoundHandle?.cancel();
    List<int> bytes;
    // Whether the screen has moved on from what the sound is for. Loading the
    // sound and starting it both take time.
    bool Function() stale;

    switch (state) {
      case CallState_Connected():
        // The start future can resolve after this event, so the pending call is
        // promoted here. A `Waiting` event can have promoted a room already.
        if (!stateController.handleConnectedEvent()) {
          return;
        }
        stale = () =>
            stateController.callId != callId ||
            stateController.callLifecycle != CallLifecycle.active;
        bytes = await readSeaBytes('connected');
        if (stale()) {
          return;
        }
      case CallState_Waiting():
        // Rooms can wait for peers without a Connected callback. Promote the
        // pending room so its normal call controls, including hangup, render.
        stateController.handleWaitingEvent();
        return;
      case CallState_RoomJoin():
        stateController.roomJoin(state.field0);
        return; // TODO add room join sound
      case CallState_RoomLeave():
        stateController.roomLeave(state.field0);
        return; // TODO add room leave sound
      case CallState_CallEnded():
        // Local hangup remains in `ending` until endCall confirms backend slot
        // release. Its trailing event must not clear that gate early.
        final localHangup =
            stateController.callLifecycle == CallLifecycle.ending;
        if (localHangup) {
          return;
        }
        stateController.endOfCall();
        if (state.field0.isNotEmpty &&
            navigatorKey.currentState != null &&
            navigatorKey.currentState!.mounted) {
          showErrorDialog(
              navigatorKey.currentState!.context,
              state.field1 ? 'Call failed (remote)' : 'Call failed',
              state.field0);
        }

        // The next call can be on screen by then, and nothing ended in it.
        stale = () => stateController.hasLiveCall;
        bytes = await readSeaBytes('call_ended');
        if (stale()) {
          return;
        }
    }

    final FlutterSoundHandle? handle = await playSoundEffect(
      player: soundPlayer,
      bytes: bytes,
      sound: state is CallState_Connected ? 'connected' : 'call-ended',
    );
    if (stale()) {
      handle?.cancel();
      return;
    }
    otherSoundHandle = handle;
  }

  /// The backend reports every event here, in order. A handler that throws
  /// costs the event it was called for.
  Future<void> handle(CoreEvent event) async {
    switch (event) {
      case CoreEvent_IncomingCall(:final field0):
        await _incomingCall(field0);
      case CoreEvent_IncomingCallClosed(:final promptId):
        _incomingCallClosed(promptId);
      case CoreEvent_Call(:final callId, :final state):
        await _callState(callId, state);
      case CoreEvent_Session(:final peerId, :final status):
        stateController.updateSession((peerId, status));
      case CoreEvent_Statistics(:final field0):
        statisticsController.setStatistics(field0);
      case CoreEvent_Chat(:final field0):
        chatStateController.messageReceived(field0);
      case CoreEvent_Manager(:final field0):
        stateController.setSessionManager(field0);
      case CoreEvent_Video(:final field0):
        stateController.videoLifecycle(field0);
    }
  }
}
