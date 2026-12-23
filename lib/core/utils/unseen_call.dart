import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/console.dart';

/// Whether [state] arrived while the app shows no call, so nothing should react
/// to it.
///
/// A call that connects then would leave the microphone open with no way to see
/// or end it, so it is ended here. The backend does not connect a call the app
/// cannot show, which makes this a last resort.
Future<bool> isForUnseenCall(
  CallState state, {
  required StateController stateController,
  required Telepathy telepathy,
}) async {
  if (stateController.hasLiveCall) {
    return false;
  }
  if (state is CallState_Connected) {
    DebugConsole.error('ending a call that connected while none was shown');
    await telepathy.endCall();
  }
  return true;
}
