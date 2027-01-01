import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

// The file type the picker's platform interface hands out; the app reaches
// it only through file_picker.
// ignore: depend_on_referenced_packages
import 'package:cross_file/cross_file.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/preferences_controller.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/screens/settings/sections/audio/audio_settings.dart';

import '../../../../support/app_shell_harness.dart';
import '../../../../support/control_finders.dart';
import '../../../../support/mock_app.dart';
import '../../../../support/native_rust_lib.dart';
import '../../../../support/preferences/refusing_preferences.dart';
import '../../../../support/platform/ringtone_files.dart';

/// Answers every pick with [picked]. It stands in for the platform picker,
/// which has no implementation in widget tests.
class _Picker extends FilePickerPlatform {
  PlatformFile? picked;

  /// Keeps the picker open until it is completed.
  Completer<PlatformFile?>? held;

  @override
  Future<PlatformFile?> pickFile({
    String? dialogTitle,
    String? initialDirectory,
    FileType type = FileType.any,
    List<String>? allowedExtensions,
    Function(FilePickerStatus)? onFileLoading,
    int compressionQuality = 0,
    AndroidOptions androidOptions = const AndroidOptions(),
    DarwinOptions darwinOptions = const DarwinOptions(),
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) =>
      held?.future ?? Future<PlatformFile?>.value(picked);
}

/// A picked file, the way the desktop pickers report one.
final class _DiskFile extends PlatformFile {
  _DiskFile(this._file);

  final File _file;

  @override
  String get name => _file.uri.pathSegments.last;

  @override
  Uri get uri => _file.absolute.uri;

  @override
  XFile get xFile => XFile(_file.path);

  @override
  int? lengthSync() => _file.lengthSync();

  @override
  Future<int?> length() => _file.length();

  @override
  Future<Uint8List> readAsBytes() => _file.readAsBytes();

  @override
  Stream<Uint8List> readAsByteStream() =>
      _file.openRead().map(Uint8List.fromList);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(initNativeRustLib);
  tearDownAll(RustLib.dispose);

  late Directory directory;
  late _Picker picker;

  setUp(() {
    directory = useScratchSupportDirectory();
    final FilePickerPlatform realPicker = FilePickerPlatform.instance;
    addTearDown(() => FilePickerPlatform.instance = realPicker);
    FilePickerPlatform.instance = picker = _Picker();
  });

  final Finder button = buttonOf(find.text('Select custom ringtone file'));
  final Finder error = find.text('Could Not Use Ringtone');

  Future<MockApp> openAudioSettings(WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    await app.pump(
      tester,
      home: const SingleChildScrollView(
        child: AudioSettings(
          constraints: BoxConstraints(maxWidth: 800, maxHeight: 2000),
        ),
      ),
    );
    return app;
  }

  /// Picks [file], or closes the picker without one, and waits until [settled].
  Future<void> pick(
    WidgetTester tester,
    File? file, {
    required bool Function() settled,
  }) async {
    picker.picked = file == null ? null : _DiskFile(file);
    await tester.ensureVisible(button);
    await tester.tap(button);
    for (int i = 0; i < 200 && !settled(); i++) {
      await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 20)));
      await tester.pump();
    }
    await settle(tester);
  }

  testWidgets('a file that cannot be converted keeps the previous ringtone',
      (WidgetTester tester) async {
    final MockApp app = await openAudioSettings(tester);
    final File good = File('${directory.path}/Für Elise.wav')
      ..writeAsBytesSync(silentWav());
    await pick(tester, good,
        settled: () => app.preferences.customRingtoneFile != null);
    expect(app.preferences.customRingtoneFile, good.path);
    final Uint8List sent = app.telepathy.customRingtones.single!;

    final File broken = File('${directory.path}/broken.wav')
      ..writeAsStringSync('RIFF, but not really a sound');
    await pick(tester, broken,
        settled: () =>
            tester.any(error) ||
            app.preferences.customRingtoneFile == broken.path);

    expect(app.preferences.customRingtoneFile, good.path);
    expect(await app.options.getString('customRingtoneFile'), good.path);
    expect(app.telepathy.customRingtones, <Uint8List>[sent]);
    expect(File('${directory.path}/ringtone.sea').readAsBytesSync(), sent);
    expect(error, findsOneWidget);
  });

  testWidgets('a ringtone deep in the folders is shown with its whole path',
      (WidgetTester tester) async {
    final MockApp app = await openAudioSettings(tester);
    final Directory deep = Directory(
        '${directory.path}/Musik/Klassische Klavierstücke/Ludwig van Beethoven')
      ..createSync(recursive: true);
    final File file = File('${deep.path}/Bagatelle Nr. 25 Für Elise.wav')
      ..writeAsBytesSync(silentWav());

    await pick(tester, file,
        settled: () => app.preferences.customRingtoneFile != null);

    expect(tester.takeException(), isNull);
    final Rect path = tester.getRect(find.text(file.path));
    final Rect page = tester.getRect(find.byType(AudioSettings));
    // The path stands beside the button, or below it where it does not fit.
    expect(path.overlaps(tester.getRect(button)), isFalse);
    expect(path.left, greaterThanOrEqualTo(page.left));
    expect(path.right, lessThanOrEqualTo(page.right));
  });

  testWidgets('closing the picker without a file removes the ringtone',
      (WidgetTester tester) async {
    final MockApp app = await openAudioSettings(tester);
    final File good = File('${directory.path}/Für Elise.wav')
      ..writeAsBytesSync(silentWav());
    await pick(tester, good,
        settled: () => app.preferences.customRingtoneFile != null);

    await pick(tester, null,
        settled: () => app.telepathy.customRingtones.length == 2);

    expect(app.preferences.customRingtoneFile, isNull);
    expect(app.telepathy.customRingtones.last, isNull);
    expect(find.text(good.path), findsNothing);
    expect(error, findsNothing);
  });

  testWidgets(
      'a ringtone that cannot be removed is still shown, with the error',
      (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    SharedPreferencesAsyncPlatform.instance = RefusingPreferences()
      ..refused.add('customRingtoneFile');
    final PreferencesController preferences =
        PreferencesController(options: SharedPreferencesAsync());
    await preferences.init();
    preferences.customRingtoneFile = '/music/Für Elise.wav';
    await pumpInShell(
      tester,
      const SingleChildScrollView(
        child: AudioSettings(constraints: BoxConstraints(maxWidth: 800)),
      ),
      providers: <SingleChildWidget>[
        ...app.providers,
        ChangeNotifierProvider<PreferencesController>.value(value: preferences),
      ],
      size: wideCanvas,
    );
    await settle(tester);

    await pick(tester, null, settled: () => tester.any(error));

    expect(error, findsOneWidget);
    expect(find.text('The ringtone was not saved.'), findsOneWidget);
    expect(find.text('/music/Für Elise.wav'), findsOneWidget);
  });

  testWidgets('one change at a time, and one that fails late is not reported',
      (WidgetTester tester) async {
    for (final bool leave in <bool>[false, true]) {
      final MockApp app = await openAudioSettings(tester);
      final File broken = File('${directory.path}/broken.wav')
        ..writeAsStringSync('RIFF, but not really a sound');
      final Completer<PlatformFile?> choosing =
          picker.held = Completer<PlatformFile?>();
      await tester.ensureVisible(button);
      await tester.tap(button);
      await tester.pump();
      expect(tester.getSemantics(button), isEnabledControl(false));

      if (leave) await tester.pumpWidget(const SizedBox());
      choosing.complete(_DiskFile(broken));
      picker.held = null;
      final int logged = console.logs.length;
      for (int i = 0; i < 200 && console.logs.length == logged; i++) {
        await tester.runAsync(
            () => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();
      }
      await tester.pump(const Duration(seconds: 1));

      expect(tester.takeException(), isNull);
      expect(app.preferences.customRingtoneFile, isNull);
      expect(error, leave ? findsNothing : findsOneWidget);
      if (!leave) {
        await tester.tap(find.text('Close'));
        await settle(tester);
        expect(tester.getSemantics(button), isEnabledControl(true));
      }
    }
  });
}
