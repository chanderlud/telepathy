import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/file_utils.dart';

class PreferencesController with ChangeNotifier {
  final SharedPreferencesAsync options;

  late bool playCustomRingtones;

  /// the WAV file the custom ringtone was converted from
  late String? customRingtoneFile;

  /// whether [restoreCustomRingtone] had to remove the custom ringtone
  bool customRingtoneLost = false;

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

  Future<void> updatePlayCustomRingtones(bool play) async {
    playCustomRingtones = play;
    await options.setBool('playCustomRingtones', play);
    notifyListeners();
  }

  /// The last change to the custom ringtone, once it has finished either way.
  Future<void> _ringtoneTurn = Future<void>.value();

  /// Runs [change] after the ringtone changes that were asked for before it.
  /// Each of them reads and replaces the same stored file, the setting and the
  /// backend's ringtone, so two at once leave those three disagreeing.
  Future<void> _inTurn(Future<void> Function() change) {
    final Future<void> result = _ringtoneTurn.then((_) => change());
    _ringtoneTurn = result.then((_) {}, onError: (Object _) {});
    return result;
  }

  /// Converts the WAV file at [path] into the custom ringtone. An error leaves
  /// the previous one in use.
  Future<void> selectCustomRingtone(String path, Telepathy telepathy) =>
      _inTurn(() => _selectCustomRingtone(path, telepathy));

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
      _inTurn(() => _clearCustomRingtone(telepathy));

  Future<void> _clearCustomRingtone(Telepathy telepathy) async {
    await options.remove('customRingtoneFile');
    customRingtoneFile = null;
    telepathy.setCustomRingtone();
    await deleteStoredRingtone();
    notifyListeners();
  }

  /// Hands the stored ringtone to [telepathy]. Older versions stored only the
  /// path of the WAV file, which is then converted again. A failure clears the
  /// setting and sets [customRingtoneLost].
  Future<void> restoreCustomRingtone(Telepathy telepathy) =>
      _inTurn(() => _restoreCustomRingtone(telepathy));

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
    } catch (error) {
      DebugConsole.warn('Could not restore the custom ringtone: $error');
      await _clearCustomRingtone(telepathy);
      customRingtoneLost = true;
    }
  }

  Future<void> updateEfficiencyMode(bool enabled) async {
    efficiencyMode = enabled;
    await options.setBool('efficiencyMode', enabled);
    notifyListeners();
  }

  Future<void> updateAutomaticUpdateChecks(bool enabled) async {
    automaticUpdateChecks = enabled;
    await options.setBool('automaticUpdateChecks', enabled);
    notifyListeners();
  }
}
