import 'package:flutter/widgets.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/index.dart';

/// Runs [startRequest] for the call or room that is pending on screen, then
/// plays the outgoing sound for as long as that call is connecting.
Future<void> runOutgoingCallStartLifecycle({
  required BuildContext context,
  required StateController stateController,
  required SoundPlayer player,
  required Future<int?> Function() startRequest,
  VoidCallback? onStartAccepted,
}) async {
  int? callId;
  DartError? failure;
  try {
    await requireMicrophonePermission();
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
