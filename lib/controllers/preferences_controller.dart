import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/rust/types.dart';

class PreferencesController with ChangeNotifier {
  final SharedPreferencesAsync options;

  /// whether to play custom ringtones
  late bool playCustomRingtones;

  /// the custom ringtone file
  late String? customRingtoneFile;

  late bool efficiencyMode;

  late bool automaticUpdateChecks;

  /// Which key exchanges sessions may use; the web build cannot do post-quantum.
  late EncryptionPolicy encryptionPolicy;

  PreferencesController({required this.options});

  Future<void> init() async {
    playCustomRingtones = await options.getBool('playCustomRingtones') ?? true;
    customRingtoneFile = await options.getString('customRingtoneFile');
    efficiencyMode = await options.getBool('efficiencyMode') ?? false;
    automaticUpdateChecks =
        await options.getBool('automaticUpdateChecks') ?? true;
    final String? policy = await options.getString('encryptionPolicy');
    encryptionPolicy = kIsWeb
        ? EncryptionPolicy.preferPostQuantum
        : EncryptionPolicy.values.firstWhere((value) => value.name == policy,
            orElse: () => EncryptionPolicy.preferPostQuantum);
    notifyListeners();
  }

  Future<void> updatePlayCustomRingtones(bool play) async {
    playCustomRingtones = play;
    await options.setBool('playCustomRingtones', play);
    notifyListeners();
  }

  Future<void> updateCustomRingtoneFile(String? file) async {
    customRingtoneFile = file;

    if (file != null) {
      await options.setString('customRingtoneFile', file);
    } else {
      await options.remove('customRingtoneFile');
    }

    notifyListeners();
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

  Future<void> updateEncryptionPolicy(EncryptionPolicy policy) async {
    encryptionPolicy = policy;
    await options.setString('encryptionPolicy', policy.name);
    notifyListeners();
  }
}
