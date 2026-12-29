import 'package:flutter/widgets.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/dialog_utils.dart';
import 'package:telepathy/core/utils/microphone_permission.dart';
import 'package:telepathy/core/utils/mobile_call.dart';

/// Asks the user to accept [contact]'s call, then for the microphone if needed.
/// [cancellation] completes when the offer ends, which can happen while the
/// system still asks for the microphone.
Future<bool> confirmIncomingCall(
  BuildContext context,
  Contact contact,
  Future<void> cancellation, {
  required VoidCallback stopRinging,
}) async {
  bool offerEnded = false;
  final Future<void> offerEnd = cancellation.then((_) => offerEnded = true);

  final bool accepted = await acceptCallPrompt(context, contact, offerEnd);
  stopRinging();
  if (!accepted) {
    return false;
  }

  try {
    // The next call cannot ring until this one has its answer, so a system
    // dialog left open must not hold it past the end of the offer.
    await Future.any([requireMicrophonePermission(), offerEnd]);
    if (offerEnded) return false;
    await Future.any([requestCallNotifications(), offerEnd]);
  } on DartError catch (error) {
    if (context.mounted) {
      showErrorDialog(context, 'Call failed', error.message);
    }
    return false;
  }
  return !offerEnded;
}
