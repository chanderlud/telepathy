import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/core/files/asset_loader.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';

Future<bool> startMobileCall({
  required StateController stateController,
  required Telepathy telepathy,
  required SoundPlayer player,
}) =>
    stateController.mobileCall.start(
      () => stateController.hangUp(telepathy),
      setMuted: (muted) => setCallMuted(
        stateController: stateController,
        telepathy: telepathy,
        player: player,
        muted: muted,
      ),
    );

Future<void> setCallMuted({
  required StateController stateController,
  required Telepathy telepathy,
  required SoundPlayer player,
  required bool muted,
}) async {
  if (stateController.callLifecycle == CallLifecycle.ending ||
      stateController.isDeafened ||
      stateController.isMuted == muted) {
    return;
  }

  final callId = stateController.callId;
  bool stillCurrent() =>
      stateController.callId == callId &&
      stateController.callLifecycle != CallLifecycle.ending;

  stateController.mute();
  telepathy.setMuted(muted: muted);

  final sound = muted ? 'mute' : 'unmute';
  final bytes = await readSeaBytes(sound);
  if (!stillCurrent()) return;
  final handle = await playSoundEffect(
    player: player,
    bytes: bytes,
    sound: sound,
  );
  if (stillCurrent()) {
    otherSoundHandle = handle;
  } else {
    handle?.cancel();
  }
}
