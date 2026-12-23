import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/app.dart';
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

/// Preferences on a disk that is full, until [failing] is cleared.
final class _FailingPreferences extends InMemorySharedPreferencesAsync {
  _FailingPreferences() : super.empty();

  bool failing = true;

  /// Runs before each failure.
  void Function()? onFailure;

  @override
  Future<bool> setString(
      String key, String value, SharedPreferencesOptions options) {
    if (failing) {
      onFailure?.call();
      throw PlatformException(code: 'no-space');
    }
    return super.setString(key, value, options);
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
    expect(second.customRingtoneLost, isFalse);
    expect(telepathy.customRingtones, <Uint8List>[sent, sent]);
    expect(support.listSync().map((FileSystemEntity entry) => entry.path),
        <String>[stored.path],
        reason: 'the temporary file must not stay behind');
  });

  test('a ringtone chosen in an older version is converted again', () async {
    await SharedPreferencesAsync().setString('customRingtoneFile', wav.path);

    final PreferencesController preferences = await start();

    expect(preferences.customRingtoneFile, wav.path);
    expect(preferences.customRingtoneLost, isFalse);
    expect(telepathy.customRingtones.single, stored.readAsBytesSync());
  });

  test('a damaged stored ringtone is removed', () async {
    await SharedPreferencesAsync().setString('customRingtoneFile', wav.path);
    stored.writeAsStringSync('not a sound');

    final PreferencesController preferences = await start();

    expect(preferences.customRingtoneFile, isNull);
    expect(preferences.customRingtoneLost, isTrue);
    expect(telepathy.customRingtones, <Uint8List?>[null]);
    expect(stored.existsSync(), isFalse);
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
    expect(second.customRingtoneLost, isFalse);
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
    expect(telepathy.customRingtones.last, before);
  });

  test('a ringtone whose setting cannot be saved changes nothing', () async {
    final _FailingPreferences platform = _FailingPreferences();
    SharedPreferencesAsyncPlatform.instance = platform;
    final PreferencesController preferences = await start();
    final File other = File('${support.path}/other.wav')
      ..writeAsBytesSync(silentWav(samples: 3200));

    // There is no ringtone to go back to yet.
    await expectLater(preferences.selectCustomRingtone(other.path, telepathy),
        throwsA(isA<PlatformException>()));
    expect(preferences.customRingtoneFile, isNull);
    expect(stored.existsSync(), isFalse);
    expect(telepathy.customRingtones.last, isNull);

    platform.failing = false;
    await preferences.selectCustomRingtone(wav.path, telepathy);
    final Uint8List before = telepathy.customRingtones.last!;
    platform.failing = true;
    await expectLater(preferences.selectCustomRingtone(other.path, telepathy),
        throwsA(isA<PlatformException>()));

    expect(preferences.customRingtoneFile, wav.path);
    expect(stored.readAsBytesSync(), before);
    expect(telepathy.customRingtones.last, before);
    expect(support.listSync().map((FileSystemEntity entry) => entry.path),
        unorderedEquals(<String>[wav.path, other.path, stored.path]),
        reason: 'the ringtone that was not taken must not stay behind');
  });

  test('a full disk leaves the stored ringtone alone', () async {
    final _FailingPreferences platform = _FailingPreferences()..failing = false;
    SharedPreferencesAsyncPlatform.instance = platform;
    final PreferencesController preferences = await start();
    await preferences.selectCustomRingtone(wav.path, telepathy);
    final Uint8List before = stored.readAsBytesSync();
    final File other = File('${support.path}/other.wav')
      ..writeAsBytesSync(silentWav(samples: 3200));
    final String temporary = '${stored.path}.tmp';
    platform
      ..failing = true
      // A directory in place of the temporary file fails every later write.
      ..onFailure = () {
        if (!File(temporary).existsSync()) Directory(temporary).createSync();
      };

    await expectLater(preferences.selectCustomRingtone(other.path, telepathy),
        throwsA(isA<PlatformException>()));

    expect(stored.readAsBytesSync(), before);
    expect(telepathy.customRingtones.last, before);
  });

  test('a removed ringtone does not come back when the next one fails',
      () async {
    final _FailingPreferences platform = _FailingPreferences()..failing = false;
    SharedPreferencesAsyncPlatform.instance = platform;
    final PreferencesController preferences = await start();
    await preferences.selectCustomRingtone(wav.path, telepathy);
    final Uint8List removed = stored.readAsBytesSync();
    await preferences.clearCustomRingtone(telepathy);
    // The file could not be deleted, which is only logged.
    stored.writeAsBytesSync(removed);
    platform.failing = true;

    await expectLater(preferences.selectCustomRingtone(wav.path, telepathy),
        throwsA(isA<PlatformException>()));

    expect(preferences.customRingtoneFile, isNull);
    expect(telepathy.customRingtones.last, isNull);
  });

  test('a ringtone that cannot be put in place changes nothing', () async {
    final PreferencesController preferences = await start();
    // The ringtone cannot replace a directory.
    Directory(stored.path).createSync();

    await expectLater(preferences.selectCustomRingtone(wav.path, telepathy),
        throwsA(isA<FileSystemException>()));

    expect(preferences.customRingtoneFile, isNull);
    expect(await preferences.options.getString('customRingtoneFile'), isNull);
    expect(telepathy.customRingtones.last, isNull);
    expect(File('${stored.path}.tmp').existsSync(), isFalse);
  });

  testWidgets('the user is told when an older ringtone cannot be converted',
      (WidgetTester tester) async {
    const MethodChannel windowManager = MethodChannel('window_manager');
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        windowManager, (MethodCall call) async => null);
    addTearDown(() => tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(windowManager, null));
    final MockApp app = await MockApp.create('empty');
    await app.options.setBool('automaticUpdateChecks', false);
    await app.options.setString('customRingtoneFile', '/gone/Für Elise.wav');
    await app.preferences.init();
    await tester
        .runAsync(() => app.preferences.restoreCustomRingtone(app.telepathy));

    await tester.pumpWidget(
        MultiProvider(providers: app.providers, child: const TelepathyApp()));
    await settle(tester);

    expect(find.text('Custom Ringtone Removed'), findsOneWidget);
    expect(await app.options.getString('customRingtoneFile'), isNull);
    expect(app.telepathy.customRingtones, <Uint8List?>[null]);
  });
}
