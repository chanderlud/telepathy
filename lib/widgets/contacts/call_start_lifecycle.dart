import 'package:flutter/widgets.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/calls/call_actions.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/calls/microphone_permission.dart';
import 'package:telepathy/core/calls/mobile_call.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/core/files/asset_loader.dart';
import 'package:telepathy/widgets/dialogs.dart';

/// Runs [startRequest] for the call or room that is pending on screen, then
/// plays the outgoing sound for as long as that call is connecting.
Future<void> runOutgoingCallStartLifecycle({
  required BuildContext context,
  required StateController stateController,
  required Telepathy telepathy,
  required SoundPlayer player,
  required Future<int?> Function() startRequest,
  VoidCallback? onStartAccepted,
}) async {
  int? callId;
  DartError? failure;
  try {
    await requireMicrophonePermission();
    if (stateController.callLifecycle != CallLifecycle.connecting) return;
    await requestCallNotifications();
    if (stateController.callLifecycle != CallLifecycle.connecting) return;
    final bool running = await startMobileCall(
      stateController: stateController,
      telepathy: telepathy,
      player: player,
    );
    if (!running || stateController.callLifecycle != CallLifecycle.connecting) {
      return;
    }
    callId = await startRequest();
  } on DartError catch (error) {
    // The user has already seen a call that ended meanwhile end.
    if (stateController.callLifecycle == CallLifecycle.connecting) {
      failure = error;
    }
  } finally {
    stateController.settleStart(callId);
  }
  if (failure != null) {
    outgoingSoundHandle?.cancel();
    if (!context.mounted) return;
    showErrorDialog(context, 'Call failed', failure.message);
    return;
  }

  // `CallState.connected` owns promotion. What follows only confirms that the
  // backend took the request.
  bool stillConnecting() =>
      callId != null &&
      stateController.callId == callId &&
      stateController.callLifecycle == CallLifecycle.connecting;

  if (!stillConnecting()) return;
  onStartAccepted?.call();
  final List<int> bytes = await readSeaBytes('outgoing');
  if (!stillConnecting()) return;
  final FlutterSoundHandle? soundHandle = await playSoundEffect(
    player: player,
    bytes: bytes,
    sound: 'outgoing',
  );
  if (stillConnecting()) {
    outgoingSoundHandle = soundHandle;
  } else {
    soundHandle?.cancel();
  }
}

/// Hangs up the call or room on screen, then plays the call-ended sound unless
/// another call took its place.
Future<void> endCallOnScreen({
  required StateController stateController,
  required Telepathy telepathy,
  required SoundPlayer player,
}) async {
  if (!await stateController.hangUp(telepathy)) return;

  final List<int> bytes = await readSeaBytes('call_ended');
  if (stateController.hasLiveCall) return;
  final FlutterSoundHandle? handle = await playSoundEffect(
    player: player,
    bytes: bytes,
    sound: 'call-ended',
  );
  if (stateController.hasLiveCall) {
    handle?.cancel();
  } else {
    otherSoundHandle = handle;
  }
}
