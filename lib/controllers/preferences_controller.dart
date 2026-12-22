import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/file_utils.dart';

class PreferencesController with ChangeNotifier {
  final SharedPreferencesAsync options;

  /// whether to play custom ringtones
  late bool playCustomRingtones;

  /// the WAV file the custom ringtone was converted from
  late String? customRingtoneFile;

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

  /// Converts the WAV file at [path] and sends it to contacts from now on.
  ///
  /// The steps that can fail come first, so an error leaves the previous
  /// ringtone in use.
  Future<void> selectCustomRingtone(String path, Telepathy telepathy) async {
    final Uint8List ringtone = await loadRingtone(path: path);
    await storeRingtone(ringtone);
    telepathy.setCustomRingtone(ringtone: ringtone);
    await options.setString('customRingtoneFile', path);
    customRingtoneFile = path;
    notifyListeners();
  }

  Future<void> clearCustomRingtone(Telepathy telepathy) async {
    await options.remove('customRingtoneFile');
    customRingtoneFile = null;
    telepathy.setCustomRingtone();
    await deleteStoredRingtone();
    notifyListeners();
  }

  /// Hands the ringtone chosen in an earlier run to [telepathy].
  Future<void> restoreCustomRingtone(Telepathy telepathy) async {
    if (customRingtoneFile == null) {
      return;
    }
    try {
      final Uint8List? stored = await readStoredRingtone();
      if (stored != null) {
        telepathy.setCustomRingtone(ringtone: stored);
      }
    } catch (error) {
      DebugConsole.warn('Could not restore the custom ringtone: $error');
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
