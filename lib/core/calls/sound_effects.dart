import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/files/asset_loader.dart';
import 'package:telepathy/core/logging/console.dart';

/// Shared, so that the backend's events and the call controls can stop each
/// other's sounds.
FlutterSoundHandle? outgoingSoundHandle;
FlutterSoundHandle? otherSoundHandle;

/// Loads the sounds that answer a press or an event, so that none of them waits for the
/// server when it is first heard.
Future<void> loadShortSounds() async {
  const sounds = [
    'mute',
    'unmute',
    'deafen',
    'undeafen',
    'connected',
    'call_ended',
  ];
  try {
    await Future.wait(sounds.map(readSeaBytes));
  } catch (error) {
    // Each sound is loaded again when it is needed.
    DebugConsole.warn('Could not load the sounds ahead of time: $error');
  }
}

Future<FlutterSoundHandle?> playSoundEffect({
  required SoundPlayer player,
  required List<int> bytes,
  required String sound,
}) async {
  try {
    return await player.play(bytes: bytes);
  } on DartError catch (error) {
    DebugConsole.error('Failed to play $sound sound: ${error.message}');
    return null;
  }
}

/// The caller chose these bytes, so a file the player rejects falls back to the
/// default ringtone. Otherwise the call would arrive silently.
Future<FlutterSoundHandle?> playIncomingRingtone({
  required SoundPlayer player,
  required List<int>? customRingtone,
}) async {
  if (customRingtone != null) {
    final FlutterSoundHandle? handle = await playSoundEffect(
      player: player,
      bytes: customRingtone,
      sound: 'custom incoming',
    );
    if (handle != null) {
      return handle;
    }
  }

  return playSoundEffect(
    player: player,
    bytes: await readSeaBytes('incoming'),
    sound: 'incoming',
  );
}
