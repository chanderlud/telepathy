import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/console.dart';

/// Whether [state] belongs to a call the app does not show. One that connects
/// is also ended here, as a last resort, because the microphone would stay open
/// with no way to end it.
Future<bool> isForUnseenCall(
  int callId,
  CallState state, {
  required StateController stateController,
  required Telepathy telepathy,
}) async {
  if (stateController.takesEventOf(callId)) {
    return false;
  }
  if (state is CallState_Connected) {
    DebugConsole.error(
        'ending call $callId, which connected without being shown');
    await telepathy.endCall(callId: callId);
  }
  return true;
}
