import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/rust/types.dart';

import '../support/mock_app.dart';
import '../support/native_rust_lib.dart';
import '../support/ringtone_files.dart';

/// Accepts only the ringtones the core accepts: SEA files.
class _Telepathy extends MockAppTelepathy {
  _Telepathy() : super(stateController: StateController());

  @override
  void setCustomRingtone({Uint8List? ringtone}) {
    if (ringtone != null && !_isSea(ringtone)) {
      throw const DartError(message: 'invalid SEA file');
    }
    super.setCustomRingtone(ringtone: ringtone);
  }
}

bool _isSea(Uint8List bytes) =>
    bytes.length >= 14 && String.fromCharCodes(bytes.take(4)) == 'seac';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(initNativeRustLib);
  tearDownAll(RustLib.dispose);

  late Directory support;
  late File stored;
  late File wav;
  late _Telepathy telepathy;

  setUp(() {
    support = useScratchSupportDirectory();
    stored = File('${support.path}/ringtone.sea');
    wav = File('${support.path}/Für Elise.wav')..writeAsBytesSync(silentWav());
    telepathy = _Telepathy();
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
  });

  /// Starts the app's preferences the way `main` does.
  Future<PreferencesController> start() async {
    final PreferencesController preferences =
        PreferencesController(options: SharedPreferencesAsync());
    await preferences.init();
    await preferences.restoreCustomRingtone(telepathy);
    return preferences;
  }

  test('a selected ringtone is restored after its WAV file is gone', () async {
    final PreferencesController first = await start();
    expect(telepathy.customRingtones, isEmpty);
    await first.selectCustomRingtone(wav.path, telepathy);
    final Uint8List sent = telepathy.customRingtones.single!;
    expect(_isSea(sent), isTrue);
    wav.deleteSync();

    final PreferencesController second = await start();

    expect(second.customRingtoneFile, wav.path);
    expect(telepathy.customRingtones, <Uint8List>[sent, sent]);
    expect(support.listSync().map((FileSystemEntity entry) => entry.path),
        <String>[stored.path],
        reason: 'the temporary file must not stay behind');
  });

  test('a removed ringtone stays removed', () async {
    final PreferencesController first = await start();
    await first.selectCustomRingtone(wav.path, telepathy);
    await first.clearCustomRingtone(telepathy);
    expect(telepathy.customRingtones.last, isNull);
    expect(stored.existsSync(), isFalse);
    telepathy.customRingtones.clear();

    final PreferencesController second = await start();

    expect(second.customRingtoneFile, isNull);
    expect(telepathy.customRingtones, isEmpty);
  });

  test('a ringtone that cannot be stored changes nothing', () async {
    final PreferencesController preferences = await start();
    await preferences.selectCustomRingtone(wav.path, telepathy);
    final Uint8List before = stored.readAsBytesSync();
    // A directory in place of the temporary file fails the write.
    Directory('${stored.path}.tmp').createSync();
    final File other = File('${support.path}/other.wav')
      ..writeAsBytesSync(silentWav());

    await expectLater(preferences.selectCustomRingtone(other.path, telepathy),
        throwsA(isA<FileSystemException>()));

    expect(preferences.customRingtoneFile, wav.path);
    expect(await preferences.options.getString('customRingtoneFile'), wav.path);
    expect(stored.readAsBytesSync(), before);
    expect(telepathy.customRingtones, hasLength(1));
  });
}
