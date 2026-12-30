import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:shared_preferences_platform_interface/types.dart';
import 'package:telepathy/app/app.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/logging/console.dart';

import '../support/mock_app.dart';
import '../support/native_rust_lib.dart';
import '../support/preferences/parked_preferences.dart';
import '../support/preferences/refusing_preferences.dart';
import '../support/platform/ringtone_files.dart';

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

/// Preferences that refuse every switch.
final class _ReadOnlyPreferences extends InMemorySharedPreferencesAsync {
  _ReadOnlyPreferences() : super.empty();

  @override
  Future<bool> setBool(
          String key, bool value, SharedPreferencesOptions options) =>
      throw PlatformException(code: 'read-only');
}

bool _isSea(Uint8List bytes) =>
    bytes.length >= 14 && String.fromCharCodes(bytes.take(4)) == 'seac';

/// Preferences on a slow disk: writes wait while [hold] is in effect.
final class _SlowPreferences extends InMemorySharedPreferencesAsync {
  _SlowPreferences() : super.empty();

  Completer<void>? _held;
  int waiting = 0;

  /// How many settings were removed.
  int removals = 0;

  void hold() => _held = Completer<void>();

  void release() {
    _held?.complete();
    _held = null;
  }

  @override
  Future<bool> setString(
      String key, String value, SharedPreferencesOptions options) async {
    final Completer<void>? held = _held;
    if (held != null) {
      waiting += 1;
      await held.future;
    }
    return super.setString(key, value, options);
  }

  @override
  Future<bool> clear(
      ClearPreferencesParameters parameters, SharedPreferencesOptions options) {
    removals += 1;
    return super.clear(parameters, options);
  }
}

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
    expect(second.customRingtoneUnread, isFalse);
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

  test('a stored ringtone that cannot be read right now is kept', () async {
    await SharedPreferencesAsync().setString('customRingtoneFile', wav.path);
    // Reading a directory fails as a file does that another program holds.
    final Directory held = Directory(stored.path)..createSync();
    console.logs.clear();

    final PreferencesController preferences = await start();

    expect(preferences.customRingtoneFile, wav.path);
    expect(preferences.customRingtoneLost, isFalse);
    expect(preferences.customRingtoneUnread, isTrue);
    expect(await preferences.options.getString('customRingtoneFile'), wav.path);
    expect(held.existsSync(), isTrue);
    expect(console.logs.map((Log log) => log.message),
        contains(startsWith('Could not restore the custom ringtone')));
  });

  test('the app starts when a damaged ringtone cannot be removed', () async {
    final RefusingPreferences store = RefusingPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    await SharedPreferencesAsync().setString('customRingtoneFile', wav.path);
    stored.writeAsStringSync('not a sound');
    store.refused.add('customRingtoneFile');
    console.logs.clear();

    final PreferencesController preferences = await start();

    expect(preferences.customRingtoneLost, isTrue);
    expect(console.logs.map((Log log) => log.message),
        contains(contains('no-space')));
  });

  test('a switch is in use before it is saved, and saves take turns', () async {
    final ParkedPreferences store = ParkedPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    final PreferencesController preferences = await start();
    expect(preferences.efficiencyMode, isFalse);
    expect(preferences.playCustomRingtones, isTrue);
    expect(preferences.automaticUpdateChecks, isTrue);
    int notifications = 0;
    preferences.addListener(() => notifications++);
    store.parking = true;

    final List<Future<void>> saves = <Future<void>>[
      preferences.updateEfficiencyMode(true),
      preferences.updateEfficiencyMode(false),
      preferences.updatePlayCustomRingtones(false),
      preferences.updateAutomaticUpdateChecks(false),
    ];
    await pumpEventQueue();
    expect(notifications, 4, reason: 'a switch does not wait for the disk');
    expect(preferences.efficiencyMode, isFalse);
    expect(preferences.playCustomRingtones, isFalse);
    expect(preferences.automaticUpdateChecks, isFalse);
    expect(store.waiting, <String>['efficiencyMode'],
        reason: 'a store may finish two writes in either order');

    final List<String> order = <String>[];
    while (store.waiting.isNotEmpty) {
      order.add(store.waiting.single);
      store.finish(store.waiting.single);
      await pumpEventQueue();
    }
    await Future.wait(saves);
    expect(order, <String>[
      'efficiencyMode',
      'efficiencyMode',
      'playCustomRingtones',
      'automaticUpdateChecks',
    ]);

    store.parking = false;
    final PreferencesController restarted = await start();
    expect(restarted.efficiencyMode, isFalse);
    expect(restarted.playCustomRingtones, isFalse);
    expect(restarted.automaticUpdateChecks, isFalse);
  });

  test('a switch that cannot be saved is still in use, and the failure logged',
      () async {
    SharedPreferencesAsyncPlatform.instance = _ReadOnlyPreferences();
    final PreferencesController preferences = await start();
    int notifications = 0;
    preferences.addListener(() => notifications++);
    console.logs.clear();

    await preferences.updateEfficiencyMode(true);

    expect(preferences.efficiencyMode, isTrue);
    expect(notifications, 1);
    expect(
        console.logs.where((Log log) =>
            log.type == 'error' && log.message.contains('read-only')),
        hasLength(1));
  });

  group('a change made while another is still being saved', () {
    late _SlowPreferences platform;
    late PreferencesController preferences;
    late File longer;

    setUp(() async {
      platform = _SlowPreferences();
      SharedPreferencesAsyncPlatform.instance = platform;
      preferences = await start();
      longer = File('${support.path}/Clair de lune.wav')
        ..writeAsBytesSync(silentWav(samples: 4800));
    });

    /// Returns once the first change waits for the slow disk.
    Future<void> firstChangeWaits() async {
      while (platform.waiting == 0) {
        await Future<void>.delayed(const Duration(milliseconds: 1));
      }
    }

    /// Every place that knows the ringtone agrees on [path], or on none.
    Future<void> expectRingtone(String? path) async {
      expect(preferences.customRingtoneFile, path);
      expect(
          await SharedPreferencesAsync().getString('customRingtoneFile'), path);
      expect(telepathy.customRingtones.last,
          path == null ? isNull : stored.readAsBytesSync());
      expect(stored.existsSync(), path != null);
      expect(File('${stored.path}.tmp').existsSync(), isFalse);

      telepathy.customRingtones.clear();
      final PreferencesController restarted = await start();
      expect(restarted.customRingtoneFile, path);
      expect(restarted.customRingtoneLost, isFalse);
      expect(telepathy.customRingtones,
          path == null ? isEmpty : <Uint8List>[stored.readAsBytesSync()]);
    }

    test('a removal waits for the selection that was asked for first',
        () async {
      platform.hold();
      final Future<void> selection =
          preferences.selectCustomRingtone(wav.path, telepathy);
      await firstChangeWaits();

      // A removal starts by clearing the setting, with no wait before it.
      final Future<void> removal = preferences.clearCustomRingtone(telepathy);
      await pumpEventQueue();
      expect(platform.removals, 0,
          reason: 'the removal has not started while the selection is out');

      platform.release();
      await Future.wait(<Future<void>>[selection, removal]);

      expect(platform.removals, 1);
      await expectRingtone(null);
    });

    test('a second selection is the one in use once both are done', () async {
      platform.hold();
      final Future<void> first =
          preferences.selectCustomRingtone(wav.path, telepathy);
      await firstChangeWaits();
      final Future<void> second =
          preferences.selectCustomRingtone(longer.path, telepathy);
      await pumpEventQueue();

      platform.release();
      await Future.wait(<Future<void>>[first, second]);

      expect(stored.lengthSync(),
          greaterThan(telepathy.customRingtones.first!.length),
          reason: 'the longer ringtone is the stored one');
      await expectRingtone(longer.path);
    });

    test('a selection that fails does not hold up the next one', () async {
      final File damaged = File('${support.path}/damaged.wav')
        ..writeAsStringSync('not a sound');

      final Future<void> first =
          preferences.selectCustomRingtone(damaged.path, telepathy);
      final Future<void> second =
          preferences.selectCustomRingtone(wav.path, telepathy);

      await expectLater(first, throwsA(isA<DartError>()));
      await second;
      await expectRingtone(wav.path);
    });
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

  test('a ringtone that cannot replace the last one leaves its name stored',
      () async {
    final PreferencesController preferences = await start();
    await preferences.selectCustomRingtone(wav.path, telepathy);
    // The setting changes before the file does, and the file cannot.
    stored.deleteSync();
    Directory(stored.path).createSync();

    await expectLater(
        preferences.selectCustomRingtone(
            (File('${support.path}/other.wav')..writeAsBytesSync(silentWav()))
                .path,
            telepathy),
        throwsA(isA<FileSystemException>()));

    expect(preferences.customRingtoneFile, wav.path);
    expect(await preferences.options.getString('customRingtoneFile'), wav.path);
  });

  test('a ringtone whose setting cannot be removed stays in use', () async {
    final RefusingPreferences store = RefusingPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    final PreferencesController preferences = await start();
    await preferences.selectCustomRingtone(wav.path, telepathy);
    store.refused.add('customRingtoneFile');

    await expectLater(preferences.clearCustomRingtone(telepathy),
        throwsA(isA<PlatformException>()));

    expect(preferences.customRingtoneFile, wav.path);
    expect(telepathy.customRingtones.last, isNotNull);
    expect(stored.existsSync(), isTrue);
  });

  test('a ringtone that failed is undone before the next change starts',
      () async {
    for (final bool hadOne in <bool>[false, true]) {
      final ParkedPreferences store = ParkedPreferences();
      SharedPreferencesAsyncPlatform.instance = store;
      final PreferencesController preferences = await start();
      if (hadOne) await preferences.selectCustomRingtone(wav.path, telepathy);
      if (stored.existsSync()) stored.deleteSync();
      // The ringtone cannot replace a directory.
      Directory(stored.path).createSync();
      store.parking = true;
      Future<void> writeWaits() async {
        while (store.waiting.isEmpty) {
          await Future<void>.delayed(const Duration(milliseconds: 1));
        }
      }

      final Future<void> failure = expectLater(
          preferences.selectCustomRingtone(wav.path, telepathy),
          throwsA(isA<FileSystemException>()));
      final Future<void> removal = preferences.clearCustomRingtone(telepathy);
      await writeWaits();
      store.finish('customRingtoneFile');
      await writeWaits();
      await pumpEventQueue();
      expect(store.waiting, hasLength(1),
          reason: 'a store may finish the undo after the removal');

      store.parking = false;
      store.finish('customRingtoneFile');
      await failure;
      await removal;
      expect(await SharedPreferencesAsync().getString('customRingtoneFile'),
          isNull);
      Directory(stored.path).deleteSync();
    }
  });

  test('choosing and removing a ringtone is announced once it is done',
      () async {
    final PreferencesController preferences = await start();
    final List<String?> announced = <String?>[];
    preferences
        .addListener(() => announced.add(preferences.customRingtoneFile));

    await preferences.selectCustomRingtone(wav.path, telepathy);
    await preferences.clearCustomRingtone(telepathy);

    expect(announced, <String?>[wav.path, null]);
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
