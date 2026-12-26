import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/console.dart';

/// Whether [state] belongs to a call the app does not show, so nothing should
/// react to it.
///
/// A call that connects then would leave the microphone open with no way to see
/// or end it, so it is ended here. The backend does not connect a call the app
/// cannot show, which makes this a last resort.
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
