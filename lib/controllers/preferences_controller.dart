import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/file_utils.dart';
import 'package:telepathy/core/utils/turn_queue.dart';

class PreferencesController with ChangeNotifier {
  final SharedPreferencesAsync options;

  late bool playCustomRingtones;

  /// the WAV file the custom ringtone was converted from
  late String? customRingtoneFile;

  /// whether [restoreCustomRingtone] had to remove the custom ringtone
  bool customRingtoneLost = false;

  /// whether storage did not hand the custom ringtone over at the start
  bool customRingtoneUnread = false;

  late bool efficiencyMode;

  late bool automaticUpdateChecks;

  PreferencesController({required this.options});

  Future<void> init() async {
    playCustomRingtones = await options.getBool('playCustomRingtones') ?? true;
    customRingtoneFile = await options.getString('customRingtoneFile');
    efficiencyMode = await options.getBool('efficiencyMode') ?? false;
    automaticUpdateChecks =
        await options.getBool('automaticUpdateChecks') ?? true;
    notifyListeners();
  }

  final TurnQueue _switchWrites = TurnQueue();

  /// Completes once every change made so far was written.
  Future<void> settled() async {
    await _ringtoneChanges.settled;
    await _switchWrites.settled;
  }

  /// Hands every change that waits for its turn to the store at once.
  void saveNow() => _switchWrites.startWaiting();

  /// A switch is in use from the moment it is flipped. Writes take turns,
  /// because a store may finish two of them in either order, and one that
  /// fails is only logged.
  Future<void> _saveSwitch(String key, bool value) =>
      _switchWrites.add(() async {
        try {
          await options.setBool(key, value);
        } catch (error) {
          DebugConsole.error('Failed to save $key: $error');
        }
      }, mayStartEarly: true);

  Future<void> updatePlayCustomRingtones(bool play) {
    playCustomRingtones = play;
    notifyListeners();
    return _saveSwitch('playCustomRingtones', play);
  }

  /// Each change to the custom ringtone reads and replaces the same stored
  /// file, the setting and the backend's ringtone, so two at once leave those
  /// three disagreeing.
  final TurnQueue _ringtoneChanges = TurnQueue();

  /// Converts the WAV file at [path] into the custom ringtone. An error leaves
  /// the previous one in use.
  Future<void> selectCustomRingtone(String path, Telepathy telepathy) =>
      _ringtoneChanges.add(() => _selectCustomRingtone(path, telepathy));

  Future<void> _selectCustomRingtone(String path, Telepathy telepathy) async {
    final Uint8List ringtone = await loadRingtone(path: path);
    // Without the setting, a stored ringtone is one that could not be deleted.
    final String? previousPath = customRingtoneFile;
    final Uint8List? previous =
        previousPath == null ? null : await readStoredRingtone();
    try {
      await storeRingtone(ringtone, beforeReplacing: () async {
        telepathy.setCustomRingtone(ringtone: ringtone);
        await options.setString('customRingtoneFile', path);
      });
    } catch (_) {
      telepathy.setCustomRingtone(ringtone: previous);
      if (previousPath == null) {
        await options.remove('customRingtoneFile');
      } else {
        await options.setString('customRingtoneFile', previousPath);
      }
      rethrow;
    }
    customRingtoneFile = path;
    notifyListeners();
  }

  Future<void> clearCustomRingtone(Telepathy telepathy) =>
      _ringtoneChanges.add(() => _clearCustomRingtone(telepathy));

  Future<void> _clearCustomRingtone(Telepathy telepathy) async {
    await options.remove('customRingtoneFile');
    customRingtoneFile = null;
    telepathy.setCustomRingtone();
    await deleteStoredRingtone();
    notifyListeners();
  }

  /// Hands the stored ringtone to [telepathy]. Older versions stored only the
  /// path of the WAV file, which is then converted again. A ringtone the backend
  /// cannot use is removed, and [customRingtoneLost] is set. One that storage
  /// did not hand over stays for the next start, and [customRingtoneUnread] is
  /// set.
  Future<void> restoreCustomRingtone(Telepathy telepathy) =>
      _ringtoneChanges.add(() => _restoreCustomRingtone(telepathy));

  Future<void> _restoreCustomRingtone(Telepathy telepathy) async {
    final String? path = customRingtoneFile;
    if (path == null) {
      return;
    }
    try {
      final Uint8List? stored = await readStoredRingtone();
      if (stored != null) {
        telepathy.setCustomRingtone(ringtone: stored);
      } else {
        await _selectCustomRingtone(path, telepathy);
      }
    } on DartError catch (error) {
      DebugConsole.warn(
          'Could not restore the custom ringtone: ${error.message}');
      customRingtoneLost = true;
      try {
        await _clearCustomRingtone(telepathy);
      } catch (error) {
        // Startup waits for this call, so the app would not open.
        DebugConsole.error('Failed to remove the custom ringtone: $error');
      }
    } catch (error) {
      DebugConsole.warn('Could not restore the custom ringtone: $error');
      customRingtoneUnread = true;
    }
  }

  Future<void> updateEfficiencyMode(bool enabled) {
    efficiencyMode = enabled;
    notifyListeners();
    return _saveSwitch('efficiencyMode', enabled);
  }

  Future<void> updateAutomaticUpdateChecks(bool enabled) {
    automaticUpdateChecks = enabled;
    notifyListeners();
    return _saveSwitch('automaticUpdateChecks', enabled);
  }
}
