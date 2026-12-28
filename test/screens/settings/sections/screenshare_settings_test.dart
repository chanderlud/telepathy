import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/network_settings_controller.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/screens/settings/sections/screenshare_settings.dart';

import '../../../support/control_finders.dart';
import '../../../support/test_page.dart';

class _Capabilities extends Fake implements Capabilities {
  _Capabilities(this.captureDevices);

  final List<String> captureDevices;

  @override
  List<String> encoders() => ['h264', 'hevc'];

  @override
  List<String> devices() => captureDevices;
}

class _Config extends Fake implements ScreenshareConfig {
  _Config(this.captureDevices);

  final List<String> captureDevices;

  @override
  Future<Capabilities> capabilities() async => _Capabilities(captureDevices);

  @override
  Future<RecordingConfig?> recordingConfig() async => null;
}

/// A configuration whose capabilities take a while.
class _SlowConfig extends _Config {
  _SlowConfig(this.answer) : super(<String>[]);

  final Future<Capabilities> answer;

  @override
  Future<Capabilities> capabilities() => answer;
}

/// What the backend stored, as it reports it.
class _Recording extends Fake implements RecordingConfig {
  _Recording(this.values);

  final (String, String, int, int, int?) values;

  @override
  String encoder() => values.$1;

  @override
  String device() => values.$2;

  @override
  int bitrate() => values.$3;

  @override
  int framerate() => values.$4;

  @override
  int? height() => values.$5;
}

/// A configuration the backend checks slowly, and can refuse. Like the
/// backend, it reports the last values it took.
class _SavingConfig extends _Config {
  _SavingConfig() : super(<String>['gdigrab', 'ddagrab']);

  _Recording? _stored;

  @override
  Future<RecordingConfig?> recordingConfig() async => _stored;

  /// The values of each save: encoder, device, bitrate, framerate, height.
  final List<(String, String, int, int, int?)> saved =
      <(String, String, int, int, int?)>[];
  Completer<void>? verifying;
  DartError? refusal;

  @override
  Future<void> updateRecordingConfig({
    required String encoder,
    required String device,
    required int bitrate,
    required int framerate,
    int? height,
  }) async {
    saved.add((encoder, device, bitrate, framerate, height));
    await verifying?.future;
    if (refusal case final DartError error) throw error;
    _stored = _Recording(saved.last);
  }

  @override
  Uint8List toBytes() => Uint8List.fromList(<int>[saved.length, 60]);
}

void main() {
  for (final devices in [
    <String>[],
    ['gdigrab']
  ]) {
    testWidgets('fresh profile with capture devices $devices', (tester) async {
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
      final settings =
          NetworkSettingsController(options: SharedPreferencesAsync())
            ..screenshareConfig = _Config(devices);
      await pumpPageInShell(
        tester,
        const ScreenshareSettings(constraints: BoxConstraints(maxWidth: 650)),
        providers: [ChangeNotifierProvider.value(value: settings)],
      );
      await tester.pumpAndSettle();
      for (final label in ['Encoder', 'Capture Device', 'Framerate (FPS)']) {
        expect(semanticsLabelled(label), isEnabledControl(devices.isNotEmpty),
            reason: '$label selector');
      }
      final slider = findSlider();
      expect(tester.getSemantics(slider), isEnabledControl(devices.isNotEmpty));
      final save = buttonOf(find.text('Save'));
      expect(tester.getSemantics(save), isEnabledControl(false),
          reason: 'nothing to save before an edit');

      await tester.tap(slider);
      await tester.pump();
      expect(tester.takeException(), isNull);
      expect(tester.getSemantics(save), isEnabledControl(devices.isNotEmpty),
          reason: 'moving the bitrate slider makes the config savable');
    });
  }

  group('the screenshare section', () {
    late NetworkSettingsController settings;

    Future<void> open(WidgetTester tester, ScreenshareConfig config) async {
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
      settings = NetworkSettingsController(options: SharedPreferencesAsync())
        ..screenshareConfig = config;
      await pumpPageInShell(
        tester,
        const ScreenshareSettings(constraints: BoxConstraints(maxWidth: 650)),
        providers: [ChangeNotifierProvider.value(value: settings)],
      );
    }

    final Finder unavailable =
        find.text('Screen capture is unavailable on this device.');

    testWidgets('says that nothing can be captured once that is known',
        (WidgetTester tester) async {
      await open(tester, _Config(<String>[]));
      expect(unavailable, findsNothing, reason: 'the backend is still asked');
      await tester.pumpAndSettle();
      expect(unavailable, findsOneWidget);

      await tester.pumpWidget(const SizedBox());
      await open(tester, _Config(<String>['gdigrab']));
      await tester.pumpAndSettle();
      expect(unavailable, findsNothing);
    });

    testWidgets('shows what was stored', (WidgetTester tester) async {
      await open(
          tester,
          _SavingConfig()
            .._stored = _Recording(('hevc', 'ddagrab', 4000000, 60, null)));
      await tester.pumpAndSettle();

      expect(semanticsLabelled('Encoder'), isSemantics(value: 'hevc'));
      expect(
          semanticsLabelled('Capture Device'), isSemantics(value: 'ddagrab'));
      expect(
          semanticsLabelled('Framerate (FPS)'), isSemantics(value: '60 FPS'));
    });

    testWidgets('ignores an answer that comes after it closed',
        (WidgetTester tester) async {
      final Completer<Capabilities> answer = Completer<Capabilities>();
      await open(tester, _SlowConfig(answer.future));
      await tester.pumpWidget(const SizedBox());

      answer.complete(_Capabilities(<String>['gdigrab']));
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
    });
  });

  testWidgets('choosing a framerate shows it and makes the config savable',
      (tester) async {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
    final settings =
        NetworkSettingsController(options: SharedPreferencesAsync())
          ..screenshareConfig = _Config(['gdigrab', 'ddagrab']);
    await pumpPageInShell(
      tester,
      const ScreenshareSettings(constraints: BoxConstraints(maxWidth: 650)),
      providers: [ChangeNotifierProvider.value(value: settings)],
    );
    await tester.pumpAndSettle();
    expect(semanticsLabelled('Framerate (FPS)'), isSemantics(value: '30 FPS'),
        reason: 'a fresh profile defaults to 30 FPS');
    expect(semanticsLabelled('Capture Device'), isSemantics(value: 'gdigrab'));
    final save = buttonOf(find.text('Save'));
    expect(tester.getSemantics(save), isEnabledControl(false));

    await tester.tap(buttonOf(find.text('30 FPS')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('60 FPS').hitTestable());
    await tester.pumpAndSettle();

    expect(semanticsLabelled('Framerate (FPS)'), isSemantics(value: '60 FPS'));
    expect(find.text('120 FPS'), findsNothing, reason: 'the menu closed');
    expect(tester.getSemantics(save), isEnabledControl(true));

    await tester.tap(buttonOf(find.text('gdigrab')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('ddagrab').hitTestable());
    await tester.pumpAndSettle();
    expect(semanticsLabelled('Capture Device'), isSemantics(value: 'ddagrab'));
    expect(semanticsLabelled('Framerate (FPS)'), isSemantics(value: '60 FPS'),
        reason: 'changing the device keeps the chosen framerate');
  });

  group('Save', () {
    late _SavingConfig config;
    final Finder save = buttonOf(find.text('Save'));

    /// Opens the select showing [current] and picks [option].
    Future<void> pick(
        WidgetTester tester, String current, String option) async {
      await tester.tap(buttonOf(find.text(current)));
      await tester.pumpAndSettle();
      await tester.tap(find.text(option).hitTestable());
      await tester.pumpAndSettle();
    }

    late NetworkSettingsController settings;

    Future<void> showPage(WidgetTester tester) => pumpPageInShell(
          tester,
          const ScreenshareSettings(constraints: BoxConstraints(maxWidth: 650)),
          providers: [ChangeNotifierProvider.value(value: settings)],
        );

    Future<void> openPage(WidgetTester tester) async {
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
      config = _SavingConfig();
      settings = NetworkSettingsController(options: SharedPreferencesAsync())
        ..screenshareConfig = config;
      await showPage(tester);
      await tester.pumpAndSettle();
    }

    /// The page with 60 FPS chosen, which is not saved yet.
    Future<void> open(WidgetTester tester) async {
      await openPage(tester);
      await pick(tester, '30 FPS', '60 FPS');
    }

    testWidgets('carries every option changed since the page opened',
        (tester) async {
      await open(tester);
      await pick(tester, 'h264', 'hevc');
      await pick(tester, 'gdigrab', 'ddagrab');
      await pick(tester, '60 FPS', '120 FPS');
      final Rect slider = tester.getRect(findSlider());
      await tester
          .tapAt(Offset(slider.left + slider.width * 0.75, slider.center.dy));
      await tester.pump();

      await tester.tap(save);
      await tester.pumpAndSettle();

      final (encoder, device, bitrate, framerate, _) = config.saved.single;
      expect((encoder, device, framerate), ('hevc', 'ddagrab', 120));
      // Three quarters of the way from 0.5 to 10 Mbit/s.
      expect(bitrate, closeTo(7625000, 200000));
    });

    for (final (String current, String option, (String, String) expected)
        in <(String, String, (String, String))>[
      ('h264', 'hevc', ('hevc', 'gdigrab')),
      ('gdigrab', 'ddagrab', ('h264', 'ddagrab')),
    ]) {
      testWidgets('can start from a change of $current to $option',
          (tester) async {
        await openPage(tester);
        expect(tester.getSemantics(save), isEnabledControl(false));

        await pick(tester, current, option);
        expect(tester.getSemantics(save), isEnabledControl(true));
        await tester.tap(save);
        await tester.pumpAndSettle();

        expect(
            config.saved.single, (expected.$1, expected.$2, 2000000, 30, null));
      });
    }

    testWidgets('hands the chosen values to the backend and stores them',
        (tester) async {
      await open(tester);
      config.verifying = Completer<void>();

      await tester.tap(save);
      await tester.pump();
      expect(find.text('Verifying'), findsOneWidget);
      expect(tester.getSemantics(buttonOf(find.text('Verifying'))),
          isEnabledControl(false),
          reason: 'one check at a time');
      expect(config.saved, [('h264', 'gdigrab', 2000000, 60, null)]);
      expect(
          await SharedPreferencesAsync().getString('screenshareConfigBuffer'),
          isNull,
          reason: 'nothing is stored before the backend took the values');

      config.verifying!.complete();
      await tester.pumpAndSettle();
      expect(find.text('Verifying'), findsNothing);
      expect(tester.getSemantics(save), isEnabledControl(false),
          reason: 'nothing is left to save');
      expect(
          await SharedPreferencesAsync().getString('screenshareConfigBuffer'),
          base64Encode(<int>[1, 60]));
      expect(semanticsLabelled('Framerate (FPS)'), isSemantics(value: '60 FPS'),
          reason: 'the form shows what the backend took');
    });

    testWidgets('a second save keeps what the first one stored',
        (tester) async {
      await open(tester);
      await tester.tap(save);
      await tester.pumpAndSettle();
      expect(config.saved, [('h264', 'gdigrab', 2000000, 60, null)]);

      await tester.tap(buttonOf(find.text('gdigrab')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('ddagrab').hitTestable());
      await tester.pumpAndSettle();
      await tester.tap(save);
      await tester.pumpAndSettle();

      expect(config.saved.last, ('h264', 'ddagrab', 2000000, 60, null),
          reason: 'only the capture device was changed');
      expect(
          semanticsLabelled('Capture Device'), isSemantics(value: 'ddagrab'));
      expect(
          semanticsLabelled('Framerate (FPS)'), isSemantics(value: '60 FPS'));
    });

    testWidgets('locks the form until the backend has answered',
        (tester) async {
      await open(tester);
      config.verifying = Completer<void>();
      await tester.tap(save);
      await tester.pumpAndSettle();

      void expectLocked(bool locked) {
        for (final String label in <String>[
          'Encoder',
          'Capture Device',
          'Framerate (FPS)',
        ]) {
          expect(semanticsLabelled(label), isEnabledControl(!locked),
              reason: label);
        }
        expect(tester.getSemantics(findSlider()), isEnabledControl(!locked));
      }

      expectLocked(true);
      config.verifying!.complete();
      await tester.pumpAndSettle();
      expectLocked(false);
    });

    testWidgets('that still runs is waited for by a page opened meanwhile',
        (tester) async {
      await open(tester);
      config.verifying = Completer<void>();
      await tester.tap(save);
      await tester.pump();
      await tester.pumpWidget(const SizedBox.shrink());

      await showPage(tester);
      expect(semanticsLabelled('Framerate (FPS)'), isEnabledControl(false),
          reason: 'the options in use are not known yet');
      config.verifying!.complete();
      await tester.pumpAndSettle();
      expect(
          semanticsLabelled('Framerate (FPS)'), isSemantics(value: '60 FPS'));

      await pick(tester, 'h264', 'hevc');
      await tester.tap(save);
      await tester.pumpAndSettle();
      expect(config.saved.last, ('hevc', 'gdigrab', 2000000, 60, null),
          reason: 'only the encoder was changed');
    });

    testWidgets('says why the backend refused, and can be pressed again',
        (tester) async {
      await open(tester);
      config.refusal =
          const DartError(message: 'h264 cannot encode 60 FPS on this GPU');

      await tester.tap(save);
      await tester.pumpAndSettle();

      expect(find.text('Error in Encoder Selection'), findsOneWidget);
      expect(
          find.text('h264 cannot encode 60 FPS on this GPU'), findsOneWidget);
      expect(
          await SharedPreferencesAsync().getString('screenshareConfigBuffer'),
          isNull);
      await tester.tap(buttonOf(find.text('Close')));
      await tester.pumpAndSettle();
      expect(tester.getSemantics(save), isEnabledControl(true));
      expect(semanticsLabelled('Framerate (FPS)'), isSemantics(value: '60 FPS'),
          reason: 'the choice is kept for another try');

      config.refusal = null;
      await tester.tap(save);
      await tester.pumpAndSettle();
      expect(config.saved, hasLength(2));
      expect(
          await SharedPreferencesAsync().getString('screenshareConfigBuffer'),
          base64Encode(<int>[2, 60]));
    });

    for (final bool refused in <bool>[false, true]) {
      testWidgets(
          'that is ${refused ? 'refused' : 'taken'} after the page closed '
          'leaves the next page alone', (tester) async {
        await open(tester);
        config.verifying = Completer<void>();
        await tester.tap(save);
        await tester.pump();

        await tester.pumpWidget(const SizedBox.shrink());
        if (refused) {
          config.refusal = const DartError(message: 'no such encoder');
        }
        config.verifying!.complete();
        await tester.pumpAndSettle();

        expect(tester.takeException(), isNull);
        expect(
            await SharedPreferencesAsync().getString('screenshareConfigBuffer'),
            refused ? isNull : base64Encode(<int>[1, 60]),
            reason: 'what the backend took is stored, page or no page');
      });
    }
  });
}
