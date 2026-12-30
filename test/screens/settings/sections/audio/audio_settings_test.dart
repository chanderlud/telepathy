import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:ui' show Tristate;

import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/screens/settings/sections/audio/audio_settings.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../support/control_finders.dart';
import '../../../../support/fake_contact.dart';
import '../../../../support/platform/microphone_permission.dart';
import '../../../../support/test_page.dart';

void main() {
  late FakeMicrophonePermission microphone;

  setUp(() {
    microphone = FakeMicrophonePermission()..install();
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets(
      'Sound Test shows the audio error dialog and clears inAudioTest after a DartError',
      (WidgetTester tester) async {
    final telepathy = _FakeTelepathy();
    final stateController = StateController();
    final audioSettingsController = _FakeAudioSettingsController();

    final audioDevices = _FakeAudioDevices(telepathy: telepathy);
    final preferencesController = _FakePreferencesController();
    final networkSettingsController = _FakeNetworkSettingsController();

    await pumpPageInShell(
      tester,
      const SingleChildScrollView(
        child: AudioSettings(
          constraints: BoxConstraints(maxWidth: 800, maxHeight: 2000),
        ),
      ),
      providers: [
        ChangeNotifierProvider<StateController>.value(value: stateController),
        ChangeNotifierProvider<AudioSettingsController>.value(
          value: audioSettingsController,
        ),
        ChangeNotifierProvider<PreferencesController>.value(
          value: preferencesController,
        ),
        ChangeNotifierProvider<NetworkSettingsController>.value(
          value: networkSettingsController,
        ),
        ChangeNotifierProvider<AudioDevices>.value(value: audioDevices),
        ChangeNotifierProvider<StatisticsController>.value(
          value: StatisticsController(),
        ),
        Provider<Telepathy>.value(value: telepathy),
        Provider<SoundPlayer>.value(value: _FakeSoundPlayer()),
      ],
    );

    await tester.tap(buttonOf(find.text('Sound Test')));
    await tester.pump();

    expect(buttonOf(find.text('End Test')), findsOneWidget);
    expect(stateController.inAudioTest, isTrue);

    telepathy.completeAudioTestError();
    await tester.pumpAndSettle();

    expect(find.text('Error in Audio Test'), findsOneWidget);
    expect(find.text('microphone unavailable'), findsOneWidget);
    expect(buttonOf(find.text('Sound Test')), findsOneWidget);
    expect(buttonOf(find.text('End Test')), findsNothing);
    expect(stateController.inAudioTest, isFalse);
  });

  testWidgets('Sound Test does not start when the microphone is refused',
      (WidgetTester tester) async {
    microphone.answer = PermissionStatus.permanentlyDenied;
    await _pumpAudioSettings(
      tester,
      _FakeAudioDevices(telepathy: _FakeTelepathy()),
      _FakeAudioSettingsController(),
    );
    expect(microphone.requests, 0);

    await tester.tap(buttonOf(find.text('Sound Test')));
    await tester.pumpAndSettle();

    expect(microphone.requests, 1);
    expect(find.text('Error in Audio Test'), findsOneWidget);
    expect(find.textContaining('needs the microphone'), findsOneWidget);
    expect(buttonOf(find.text('End Test')), findsNothing);
  }, variant: askingPlatforms);

  testWidgets('fits a phone at twice the text size',
      (WidgetTester tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 2.0;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final telepathy = _FakeTelepathy();

    // A Pixel 7 is 412 px wide, and the settings page keeps 20 px on each side.
    await _pumpAudioSettings(
      tester,
      _FakeAudioDevices(telepathy: telepathy),
      _FakeAudioSettingsController(),
      width: 372,
      size: const Size(412, 915),
    );

    expect(tester.takeException(), isNull);
    final Rect page = tester.getRect(find.byType(AudioSettings));
    for (final String label in <String>['Sound Test', 'Vanilla']) {
      final Rect text = tester.getRect(find.text(label));
      expect(text.left, greaterThanOrEqualTo(page.left), reason: label);
      expect(text.right, lessThanOrEqualTo(page.right), reason: label);
    }
    final RenderParagraph soundTest =
        tester.renderObject<RenderParagraph>(find.text('Sound Test'));
    expect(
        soundTest.size.height,
        greaterThanOrEqualTo(
            soundTest.getMaxIntrinsicHeight(soundTest.size.width) - 0.01),
        reason: 'the label is cut off below its first line');
  });

  testWidgets('labelled switches and sliders drive audio and codec settings',
      (WidgetTester tester) async {
    final telepathy = _FakeTelepathy();
    final audioSettingsController = _FakeAudioSettingsController();
    final preferencesController = _FakePreferencesController();
    final networkSettingsController = _FakeNetworkSettingsController();
    final player = _FakeSoundPlayer();
    await _pumpAudioSettings(
      tester,
      _FakeAudioDevices(telepathy: telepathy),
      audioSettingsController,
      preferencesController: preferencesController,
      networkSettingsController: networkSettingsController,
      player: player,
    );

    // Efficiency mode: the switch is named after its row and reports its
    // toggled state.
    final efficiency = _toggleLabelled('Enable Efficiency Mode');
    expect(
      tester.getSemantics(efficiency),
      isSemantics(
        label: 'Enable Efficiency Mode',
        hasToggledState: true,
        isToggled: false,
        hasEnabledState: true,
        isEnabled: true,
      ),
    );
    await tester.tap(efficiency);
    await tester.pumpAndSettle();
    expect(preferencesController.efficiencyMode, isTrue);
    expect(telepathy.efficiencyModeCalls, <bool>[true]);
    expect(
      tester.getSemantics(efficiency),
      isSemantics(
        label: 'Enable Efficiency Mode',
        hasToggledState: true,
        isToggled: true,
        hasEnabledState: true,
        isEnabled: true,
      ),
    );

    // Sound effect volume spans -20..20 dB; its current value is announced
    // with the dB label, and tapping the middle of the track sets 0 dB.
    final volume = _sliderLabelled('Sound Effect Volume');
    await tester.ensureVisible(volume);
    await tester.pumpAndSettle();
    expect(tester.getSemantics(volume),
        isSemantics(label: 'Sound Effect Volume', value: '-10.00 db'));
    await tester.tap(volume);
    await tester.pumpAndSettle();
    expect(audioSettingsController.soundVolume, closeTo(0, 0.5));
    expect(player.volumes.single, audioSettingsController.soundVolume);

    // Residual bits spans 2..8 bits: three quarters along the track is 6.5.
    final residualBits = _sliderLabelled('Residual Bits');
    await tester.ensureVisible(residualBits);
    await tester.pumpAndSettle();
    final Rect track = tester.getRect(residualBits);
    await tester
        .tapAt(Offset(track.left + track.width * 0.75, track.center.dy));
    await tester.pumpAndSettle();
    expect(networkSettingsController.codecConfig.residualBits, 6.5);
    expect(tester.getSemantics(residualBits),
        isSemantics(label: 'Residual Bits', value: '6.5'));

    await tester.tap(_toggleLabelled('Variable Bitrate (VBR)'));
    await tester.pumpAndSettle();
    expect(networkSettingsController.codecConfig.vbr, isFalse);

    // Turning the codec off hides its dependent controls.
    await tester.tap(_toggleLabelled('Enable Codec'));
    await tester.pumpAndSettle();
    expect(networkSettingsController.codecConfig.enabled, isFalse);
    expect(telepathy.codecConfigs.last, networkSettingsController.codecConfig,
        reason: 'the next call uses what the screen shows');
    expect(_toggleLabelled('Variable Bitrate (VBR)'), findsNothing);
    expect(_sliderLabelled('Residual Bits'), findsNothing);
  });

  testWidgets('does not warn before first refresh or for available selections',
      (WidgetTester tester) async {
    final audioDevices = _FakeAudioDevices(telepathy: _FakeTelepathy());
    final settings = _FakeAudioSettingsController()
      ..inputDeviceId = 'input-1'
      ..outputDeviceId = null;

    await _pumpAudioSettings(tester, audioDevices, settings);
    expect(find.text('Selected input device is unavailable'), findsNothing);
    expect(find.text('Selected output device is unavailable'), findsNothing);

    audioDevices.publish(
      inputDevices: const [AudioDevice(name: 'Desk Mic', id: 'input-1')],
      outputDevices: const [AudioDevice(name: 'Speakers', id: 'output-1')],
      hasLoadedDevices: true,
    );
    await tester.pump();

    expect(find.text('Selected input device is unavailable'), findsNothing);
    expect(find.text('Selected output device is unavailable'), findsNothing);
  });

  testWidgets('warns independently when selected devices disappear',
      (WidgetTester tester) async {
    final audioDevices = _FakeAudioDevices(telepathy: _FakeTelepathy());
    final settings = _FakeAudioSettingsController()
      ..inputDeviceId = 'input-missing'
      ..outputDeviceId = 'output-missing';

    await _pumpAudioSettings(tester, audioDevices, settings);
    audioDevices.publish(hasLoadedDevices: true);
    await tester.pump();

    expect(find.text('Selected input device is unavailable'), findsOneWidget);
    expect(find.text('Selected output device is unavailable'), findsOneWidget);
  });

  testWidgets('removes warning after selecting an available device or Default',
      (WidgetTester tester) async {
    final audioDevices = _FakeAudioDevices(telepathy: _FakeTelepathy());
    final settings = _FakeAudioSettingsController()
      ..inputDeviceId = 'missing-input'
      ..outputDeviceId = 'missing-output';

    await _pumpAudioSettings(tester, audioDevices, settings);
    audioDevices.publish(
      inputDevices: const [AudioDevice(name: 'Desk Mic', id: 'input-1')],
      hasLoadedDevices: true,
    );
    await tester.pump();

    await _selectDevice(tester, 'Input Device', 'Desk Mic');
    await _selectDevice(tester, 'Output Device', 'Default');
    expect(settings.inputDeviceId, 'input-1');
    expect(settings.outputDeviceId, isNull,
        reason: 'Default is stored as no explicit device');

    expect(find.text('Selected input device is unavailable'), findsNothing);
    expect(find.text('Selected output device is unavailable'), findsNothing);
  });

  testWidgets('a chosen device is used at once, and Default means none',
      (WidgetTester tester) async {
    final telepathy = _FakeTelepathy();
    final player = _FakeSoundPlayer();
    final audioDevices = _FakeAudioDevices(telepathy: telepathy);
    await _pumpAudioSettings(
        tester, audioDevices, _FakeAudioSettingsController(),
        player: player);
    audioDevices.publish(
      inputDevices: const [AudioDevice(name: 'Desk Mic', id: 'input-1')],
      outputDevices: const [AudioDevice(name: 'Headset', id: 'output-1')],
      hasLoadedDevices: true,
    );
    await tester.pump();

    await _selectDevice(tester, 'Input Device', 'Desk Mic');
    await _selectDevice(tester, 'Output Device', 'Headset');
    for (final String label in <String>['Input Device', 'Output Device']) {
      await tester.tap(buttonOf(find.text(label)));
      await tester.pumpAndSettle();
      await tester.tap(find.descendant(
          of: find.byType(TpMenuItem), matching: find.text('Default')));
      await tester.pumpAndSettle();
    }

    expect(telepathy.inputDevices, <String?>['input-1', null]);
    expect(telepathy.outputDevices, <String?>['output-1', null]);
    expect(player.outputDevices, <String?>['output-1', null],
        reason: 'sound effects follow the calls');
  });

  testWidgets('a device that is chosen or renamed elsewhere shows here',
      (WidgetTester tester) async {
    final audioDevices = _FakeAudioDevices(telepathy: _FakeTelepathy());
    final settings = _FakeAudioSettingsController();
    await _pumpAudioSettings(tester, audioDevices, settings);
    audioDevices.publish(
      inputDevices: const [AudioDevice(name: 'Desk Mic', id: 'input-1')],
      outputDevices: const [AudioDevice(name: 'Headset', id: 'output-1')],
      hasLoadedDevices: true,
    );
    await tester.pump();
    expect(semanticsLabelled('Input Device'), isSemantics(value: 'Default'));

    await settings.updateInputDevice('input-1', name: 'Desk Mic');
    await tester.pump();
    expect(semanticsLabelled('Input Device'), isSemantics(value: 'Desk Mic'));
    await settings.updateOutputDevice('output-1', name: 'Headset');
    await tester.pump();
    expect(semanticsLabelled('Output Device'), isSemantics(value: 'Headset'));

    // Only the name of a device that is unplugged comes from the settings.
    audioDevices.publish(inputDevices: const [], outputDevices: const []);
    await tester.pump();
    await settings.updateInputDevice('input-1', name: 'Kitchen Mic');
    await tester.pump();
    expect(
        semanticsLabelled('Input Device'), isSemantics(value: 'Kitchen Mic'));
    await settings.updateOutputDevice('output-1', name: 'Old Headset');
    await tester.pump();
    expect(
        semanticsLabelled('Output Device'), isSemantics(value: 'Old Headset'));
  });

  testWidgets('sliders end at the limits of what they set',
      (WidgetTester tester) async {
    final settings = _FakeAudioSettingsController();
    final network = _FakeNetworkSettingsController();
    await _pumpAudioSettings(
      tester,
      _FakeAudioDevices(telepathy: _FakeTelepathy()),
      settings,
      networkSettingsController: network,
    );
    Future<void> slideToEnds(String label) async {
      final Finder slider = _sliderLabelled(label);
      await tester.ensureVisible(slider);
      await tester.pumpAndSettle();
      final Rect box = tester.getRect(slider);
      await tester.tapAt(box.centerRight - const Offset(0.1, 0));
      await tester.pumpAndSettle();
    }

    await slideToEnds('Sound Effect Volume');
    expect(settings.soundVolume, closeTo(20, 0.1));
    await tester.tapAt(
        tester.getRect(_sliderLabelled('Sound Effect Volume')).centerLeft);
    await tester.pumpAndSettle();
    expect(settings.soundVolume, closeTo(-20, 0.1));

    // A value stored by another version is shown at the nearest end.
    for (final (double stored, double shown) in <(double, double)>[
      (1, 2),
      (9, 8),
    ]) {
      network.codecConfig = CodecConfig(
          enabled: true, vbr: true, residualBits: stored, vbrEffort: 0);
      await tester.pumpWidget(const SizedBox());
      await _pumpAudioSettings(
        tester,
        _FakeAudioDevices(telepathy: _FakeTelepathy()),
        settings,
        networkSettingsController: network,
      );
      expect(
          tester
              .widgetList<TpSlider>(find.byType(TpSlider))
              .map((TpSlider slider) => slider.value),
          contains(shown));
    }
  });

  testWidgets('stored codec bits show as what the backend receives',
      (WidgetTester tester) async {
    for (final (double stored, double used) in <(double, double)>[
      (double.nan, 2),
      (0, 2),
      (99, 8),
    ]) {
      await SharedPreferencesAsync().setDouble('codecResidualBits', stored);
      final network = _FakeNetworkSettingsController();
      network.codecConfig = await network.loadCodecConfig();
      final telepathy = _FakeTelepathy();
      await _pumpAudioSettings(tester, _FakeAudioDevices(telepathy: telepathy),
          _FakeAudioSettingsController(),
          networkSettingsController: network);

      final Finder vbr = _toggleLabelled('Variable Bitrate (VBR)');
      final TpSlider bits = tester
          .widgetList<TpSlider>(find.byType(TpSlider))
          .singleWhere((TpSlider slider) => slider.max == 8);
      expect(bits.value, used);
      await tester.ensureVisible(vbr);
      await tester.pumpAndSettle();
      await tester.tap(vbr);
      await tester.pumpAndSettle();
      expect(telepathy.codecConfigs.single.residualBits, used,
          reason: 'stored $stored');
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('devices are looked up only while the page shows',
      (WidgetTester tester) async {
    final audioDevices = _FakeAudioDevices(telepathy: _FakeTelepathy());
    await _pumpAudioSettings(
        tester, audioDevices, _FakeAudioSettingsController());
    expect(audioDevices.updating, isTrue);

    await tester.pumpWidget(const SizedBox.shrink());
    expect(audioDevices.updating, isFalse);
  });

  testWidgets('removes warning when original device reappears',
      (WidgetTester tester) async {
    final audioDevices = _FakeAudioDevices(telepathy: _FakeTelepathy());
    final settings = _FakeAudioSettingsController()..inputDeviceId = 'input-1';

    await _pumpAudioSettings(tester, audioDevices, settings);
    audioDevices.publish(hasLoadedDevices: true);
    await tester.pump();
    expect(find.text('Selected input device is unavailable'), findsOneWidget);

    audioDevices.publish(
      inputDevices: const [AudioDevice(name: 'Desk Mic', id: 'input-1')],
    );
    await tester.pump();

    expect(find.text('Selected input device is unavailable'), findsNothing);
    expect(semanticsLabelled('Input Device'), isSemantics(value: 'Desk Mic'));
    expect(settings.inputDeviceId, 'input-1');
  });

  testWidgets('names the selected device after it disconnects',
      (WidgetTester tester) async {
    const speakers = AudioDevice(
      name: 'Realtek HD Audio Speakers',
      id: 'wasapi:{0.0.0.00000000}.{3d1f6e2a-6b7c-4f1e-9a43-2c8e5b1d7f90}',
    );
    const headphones = AudioDevice(
      name: 'WH-1000XM5 Stereo — Sony',
      id: 'wasapi:{0.0.0.00000000}.{a7c2e9b4-1f38-4d6a-b05e-93e1f4c82d17}',
    );
    final audioDevices = _FakeAudioDevices(telepathy: _FakeTelepathy());
    final settings = _FakeAudioSettingsController();

    await _pumpAudioSettings(tester, audioDevices, settings);
    audioDevices.publish(
      outputDevices: const [speakers, headphones],
      hasLoadedDevices: true,
    );
    await tester.pump();
    await _selectDevice(tester, 'Output Device', headphones.name);

    audioDevices.publish(outputDevices: const [speakers]);
    await tester.pump();

    expect(find.text('Selected output device is unavailable'), findsOneWidget);
    expect(semanticsLabelled('Output Device'),
        isSemantics(value: headphones.name));

    // The name survives a restart while the device is still unplugged.
    final reloaded = AudioSettingsController(options: SharedPreferencesAsync());
    await reloaded.init();
    expect(reloaded.outputDeviceId, headphones.id);
    expect(reloaded.outputDeviceName, headphones.name);

    // The missing device is listed but cannot be picked again.
    await tester.tap(buttonOf(find.text('Output Device')));
    await tester.pumpAndSettle();
    await tester.tap(find.text(headphones.name).hitTestable().last,
        warnIfMissed: false);
    await tester.pumpAndSettle();
    expect(settings.outputDeviceId, headphones.id);
    expect(find.text(speakers.name).hitTestable(), findsOneWidget,
        reason: 'tapping the disabled row leaves the menu open');

    await tester.tap(find.text(speakers.name).hitTestable());
    await tester.pumpAndSettle();
    expect(settings.outputDeviceId, speakers.id);
    expect(settings.outputDeviceName, speakers.name);
    expect(find.text('Selected output device is unavailable'), findsNothing);
    expect(find.text(headphones.name), findsNothing,
        reason: 'a disconnected device is only listed while selected');
  });

  testWidgets('a missing selection saved without a name reads Unknown device',
      (WidgetTester tester) async {
    final audioDevices = _FakeAudioDevices(telepathy: _FakeTelepathy());
    final settings = _FakeAudioSettingsController()
      ..inputDeviceId = 'alsa:hw:CARD=Microphones,DEV=0';

    await _pumpAudioSettings(tester, audioDevices, settings);
    audioDevices.publish(
      inputDevices: const [AudioDevice(name: 'Desk Mic', id: 'input-1')],
      hasLoadedDevices: true,
    );
    await tester.pump();

    expect(find.text('Selected input device is unavailable'), findsOneWidget);
    expect(semanticsLabelled('Input Device'),
        isSemantics(value: 'Unknown device'));
    expect(semanticsLabelled('Output Device'), isSemantics(value: 'Default'));
  });

  group('Sound Test', () {
    late _FakeTelepathy telepathy;
    late StateController state;

    Future<void> open(WidgetTester tester) async {
      telepathy = _FakeTelepathy();
      state = StateController();
      await _pumpAudioSettings(
        tester,
        _FakeAudioDevices(telepathy: telepathy),
        _FakeAudioSettingsController(),
        stateController: state,
      );
    }

    testWidgets('is ended by End Test, which a press within 100 ms is not',
        (WidgetTester tester) async {
      await open(tester);

      await tester.tap(buttonOf(find.text('Sound Test')));
      await tester.pump();
      expect(state.inAudioTest, isTrue);

      // A double click must not end the test it started.
      await tester.tap(buttonOf(find.text('End Test')));
      await tester.pump();
      expect(telepathy.endedCalls, 0);
      expect(state.inAudioTest, isTrue);

      await tester.pump(const Duration(milliseconds: 100));
      await tester.tap(buttonOf(find.text('End Test')));
      await tester.pump();
      expect(telepathy.endedCalls, 1);
      expect(state.inAudioTest, isFalse);
      expect(buttonOf(find.text('Sound Test')), findsOneWidget);
      await tester.pump(const Duration(milliseconds: 100));
    });

    testWidgets('leaves no error when the page closes right after a press',
        (WidgetTester tester) async {
      await open(tester);

      await tester.tap(buttonOf(find.text('Sound Test')));
      await tester.pump();
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump(const Duration(milliseconds: 100));

      expect(tester.takeException(), isNull);
    });

    testWidgets('that fails after the page closed says nothing',
        (WidgetTester tester) async {
      await open(tester);
      await tester.tap(buttonOf(find.text('Sound Test')));
      await tester.pump(const Duration(milliseconds: 100));

      await tester.pumpWidget(const SizedBox.shrink());
      telepathy.completeAudioTestError();
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(state.inAudioTest, isFalse);
    });

    testWidgets('that has ended leaves the call after it alone',
        (WidgetTester tester) async {
      await open(tester);
      await tester.tap(buttonOf(find.text('Sound Test')));
      await tester.pump(const Duration(milliseconds: 100));

      // The backend can take a call as soon as the test let go of the audio,
      // before its answer to End Test arrives.
      final Completer<void> answer = Completer<void>();
      telepathy.endCallAnswer = answer.future;
      await tester.tap(buttonOf(find.text('End Test')));
      await tester.pump();
      state.setAcceptedCall(
          FakeContact(id: 'zoe', contactNickname: 'Zoë Müller'), 7);
      answer.complete();
      await tester.pump(const Duration(milliseconds: 100));

      expect(state.status, 'Connecting');
      expect(state.hasLiveCall, isTrue);
      expect(state.inAudioTest, isFalse);
    });

    testWidgets('gives way to a call that starts during the microphone prompt',
        (WidgetTester tester) async {
      final Completer<PermissionStatus> prompt = Completer<PermissionStatus>();
      microphone.answer = prompt.future;
      await open(tester);

      await tester.tap(buttonOf(find.text('Sound Test')));
      await tester.pump();
      state.setAcceptedCall(
          FakeContact(id: 'zoe', contactNickname: 'Zoë Müller'), 7);
      prompt.complete(PermissionStatus.granted);
      await tester.pump(const Duration(milliseconds: 100));

      expect(telepathy.audioTests, 0);
      expect(state.status, 'Connecting');
      expect(state.inAudioTest, isFalse);
    }, variant: askingPlatforms);
  });

  testWidgets('a noise suppression model is loaded and handed to the backend',
      (WidgetTester tester) async {
    final telepathy = _FakeTelepathy();
    final settings = _FakeAudioSettingsController();
    await _pumpAudioSettings(
        tester, _FakeAudioDevices(telepathy: telepathy), settings);
    // Asset loads would otherwise never finish inside the fake clock.
    final TestDefaultBinaryMessenger messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMessageHandler('flutter/assets',
        (ByteData? message) async {
      final String key = utf8.decode(message!.buffer.asUint8List());
      return ByteData.sublistView(File(key).readAsBytesSync());
    });
    addTearDown(() => messenger.setMockMessageHandler('flutter/assets', null));

    await _selectOption(tester, find.text('Vanilla'), 'Hogwash');
    expect(settings.denoiseModel, 'Hogwash');
    expect(telepathy.denoiseCalls, <bool>[true]);
    expect(telepathy.models.single,
        File('assets/models/Hogwash.rnn').readAsBytesSync());

    await _selectOption(tester, find.text('Hogwash'), 'Vanilla');
    expect(telepathy.models.last, isNull,
        reason: 'no model selects the built-in one');
  });

  group('a noise suppression model that cannot be used', () {
    late _FakeTelepathy telepathy;
    late _FakeAudioSettingsController settings;
    final Finder error = find.text('Could Not Use Noise Suppression Model');

    Future<void> open(WidgetTester tester) async {
      telepathy = _FakeTelepathy()
        ..refusedModel = const DartError(message: 'invalid model');
      settings = _FakeAudioSettingsController();
      await _pumpAudioSettings(
          tester, _FakeAudioDevices(telepathy: telepathy), settings);
      final TestDefaultBinaryMessenger messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMessageHandler('flutter/assets',
          (ByteData? message) async => ByteData.sublistView(Uint8List(4)));
      addTearDown(
          () => messenger.setMockMessageHandler('flutter/assets', null));
    }

    testWidgets('gives way to the one in use, and says so',
        (WidgetTester tester) async {
      await open(tester);

      await _selectOption(tester, find.text('Vanilla'), 'Hogwash');

      expect(error, findsOneWidget);
      expect(find.text('invalid model'), findsOneWidget);
      await tester.tap(buttonOf(find.text('Close')));
      await tester.pumpAndSettle();
      expect(settings.denoiseModel, 'Vanilla');
      expect(find.text('Vanilla'), findsOneWidget);
      expect(find.text('Hogwash'), findsNothing);
      expect(
          await SharedPreferencesAsync().getString('denoiseModel'), 'Vanilla');
      expect(settings.useDenoise, isTrue);
    });

    testWidgets('leaves noise suppression off when it was off',
        (WidgetTester tester) async {
      await open(tester);
      await _selectOption(tester, find.text('Vanilla'), 'Off');

      await _selectOption(tester, find.text('Off'), 'Hogwash');

      expect(error, findsOneWidget);
      await tester.tap(buttonOf(find.text('Close')));
      await tester.pumpAndSettle();
      expect(settings.useDenoise, isFalse);
      expect(telepathy.denoiseCalls.last, isFalse);
      expect(find.text('Hogwash'), findsNothing);
      expect(find.text('Vanilla'), findsNothing);
      expect(await SharedPreferencesAsync().getBool('useDenoise'), isFalse);
    });

    testWidgets('says nothing after the page closed',
        (WidgetTester tester) async {
      await open(tester);
      final Completer<void> parsing = Completer<void>();
      telepathy.modelAnswer = parsing.future;
      await _selectOption(tester, find.text('Vanilla'), 'Hogwash');

      await tester.pumpWidget(const SizedBox());
      parsing.complete();
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(settings.denoiseModel, 'Vanilla');
    });
  });

  testWidgets('the custom ringtone switch reaches the backend and is kept',
      (WidgetTester tester) async {
    final telepathy = _FakeTelepathy();
    final preferences = _FakePreferencesController();
    await _pumpAudioSettings(
      tester,
      _FakeAudioDevices(telepathy: telepathy),
      _FakeAudioSettingsController(),
      preferencesController: preferences,
    );

    final Finder toggle = _toggleLabelled('Play Custom Ringtones');
    await tester.ensureVisible(toggle);
    await tester.pumpAndSettle();
    await tester.tap(toggle);
    await tester.pumpAndSettle();

    expect(telepathy.playCustomRingtoneCalls, <bool>[false]);
    expect(preferences.playCustomRingtones, isFalse);
    expect(tester.getSemantics(toggle), isSemantics(isToggled: false));
  });

  testWidgets('noise suppression select turns denoise off and back on',
      (WidgetTester tester) async {
    final telepathy = _FakeTelepathy();
    final audioDevices = _FakeAudioDevices(telepathy: telepathy);
    final settings = _FakeAudioSettingsController();

    await _pumpAudioSettings(tester, audioDevices, settings);
    audioDevices.publish(hasLoadedDevices: true);
    await tester.pump();

    await _selectOption(tester, find.text('Vanilla'), 'Off');
    expect(settings.useDenoise, isFalse);
    expect(telepathy.denoiseCalls, <bool>[false]);
    expect(await SharedPreferencesAsync().getBool('useDenoise'), isFalse);
    expect(find.text('Vanilla'), findsNothing,
        reason: 'the closed select shows only the new choice');

    await _selectOption(tester, find.text('Off'), 'Vanilla');
    expect(settings.useDenoise, isTrue);
    expect(settings.denoiseModel, 'Vanilla');
    expect(telepathy.denoiseCalls, <bool>[false, true]);
    expect(await SharedPreferencesAsync().getString('denoiseModel'), 'Vanilla');
  });

  testWidgets('VBR effort starts off and saves the recommended level',
      (WidgetTester tester) async {
    final network = _FakeNetworkSettingsController();
    await _pumpAudioSettings(
      tester,
      _FakeAudioDevices(telepathy: _FakeTelepathy()),
      _FakeAudioSettingsController(),
      networkSettingsController: network,
    );

    expect(find.text('VBR Effort'), findsOneWidget);
    expect(_vbrEffortLabel(tester), 'Off');

    final slider = tester.widget<TpSlider>(_vbrEffortSlider);
    expect(slider.value, 0);
    expect(slider.max, 6);
    expect(slider.divisions, 6);

    slider.onChanged!(2);
    await tester.pumpAndSettle();

    expect(network.codecConfig.vbrEffort, 2);
    expect(_vbrEffortLabel(tester), '2 (Recommended)');
    expect(tester.widget<TpSlider>(_vbrEffortSlider).value, 2);
    expect(await SharedPreferencesAsync().getInt('codecVbrEffort'), 2);

    tester.widget<TpSlider>(_vbrEffortSlider).onChanged!(5);
    await tester.pumpAndSettle();

    expect(_vbrEffortLabel(tester), '5');
    expect(await SharedPreferencesAsync().getInt('codecVbrEffort'), 5);
  });

  testWidgets('VBR effort can be slid to its highest level and back to Off',
      (WidgetTester tester) async {
    await _pumpAudioSettings(
      tester,
      _FakeAudioDevices(telepathy: _FakeTelepathy()),
      _FakeAudioSettingsController(),
      networkSettingsController: _FakeNetworkSettingsController(),
    );
    await tester.ensureVisible(_vbrEffortSlider);
    await tester.pumpAndSettle();
    final Rect slider = tester.getRect(_vbrEffortSlider);

    await tester.tapAt(slider.centerRight - const Offset(1, 0));
    await tester.pumpAndSettle();
    expect(_vbrEffortLabel(tester), '6');
    await tester.tapAt(slider.centerLeft + const Offset(1, 0));
    await tester.pumpAndSettle();
    expect(_vbrEffortLabel(tester), 'Off');
  });

  testWidgets('VBR effort is clamped to the supported range',
      (WidgetTester tester) async {
    final network = _FakeNetworkSettingsController();
    await _pumpAudioSettings(
      tester,
      _FakeAudioDevices(telepathy: _FakeTelepathy()),
      _FakeAudioSettingsController(),
      networkSettingsController: network,
    );

    await network.updateCodec(vbrEffort: 40);
    await tester.pumpAndSettle();
    expect(network.codecConfig.vbrEffort, 6);
    expect(tester.widget<TpSlider>(_vbrEffortSlider).value, 6);
    expect(await SharedPreferencesAsync().getInt('codecVbrEffort'), 6);

    await network.updateCodec(vbrEffort: -3);
    await tester.pumpAndSettle();
    expect(network.codecConfig.vbrEffort, 0);
    expect(_vbrEffortLabel(tester), 'Off');
  });

  testWidgets('VBR effort is hidden while VBR is off',
      (WidgetTester tester) async {
    final network = _FakeNetworkSettingsController();
    await _pumpAudioSettings(
      tester,
      _FakeAudioDevices(telepathy: _FakeTelepathy()),
      _FakeAudioSettingsController(),
      networkSettingsController: network,
    );
    expect(find.text('VBR Effort'), findsOneWidget);

    await network.updateCodec(vbr: false);
    await tester.pumpAndSettle();

    expect(find.text('VBR Effort'), findsNothing);
    expect(_vbrEffortSlider, findsNothing);
    expect(find.text('Residual Bits'), findsOneWidget);
  });
}

final Finder _vbrEffortSlider = find.byWidgetPredicate(
  (widget) => widget is TpSlider && widget.semanticLabel == 'VBR Effort',
  description: 'VBR effort slider',
);

/// The value shown at the end of the "VBR Effort" row.
String? _vbrEffortLabel(WidgetTester tester) => tester
    .widgetList<Text>(find.descendant(
      of: find.widgetWithText(Row, 'VBR Effort').last,
      matching: find.byType(Text),
    ))
    .last
    .data;

Future<void> _pumpAudioSettings(
  WidgetTester tester,
  _FakeAudioDevices audioDevices,
  _FakeAudioSettingsController audioSettingsController, {
  _FakePreferencesController? preferencesController,
  _FakeNetworkSettingsController? networkSettingsController,
  _FakeSoundPlayer? player,
  StateController? stateController,
  double width = 800,
  Size? size,
}) {
  final telepathy = audioDevices.telepathy as _FakeTelepathy;
  return pumpPageInShell(
    tester,
    SingleChildScrollView(
      child: SizedBox(
        width: width,
        child: AudioSettings(
          constraints: BoxConstraints(maxWidth: width, maxHeight: 2000),
        ),
      ),
    ),
    size: size,
    providers: [
      ChangeNotifierProvider<StateController>.value(
          value: stateController ?? StateController()),
      ChangeNotifierProvider<AudioSettingsController>.value(
        value: audioSettingsController,
      ),
      ChangeNotifierProvider<PreferencesController>.value(
        value: preferencesController ?? _FakePreferencesController(),
      ),
      ChangeNotifierProvider<NetworkSettingsController>.value(
        value: networkSettingsController ?? _FakeNetworkSettingsController(),
      ),
      ChangeNotifierProvider<AudioDevices>.value(value: audioDevices),
      ChangeNotifierProvider<StatisticsController>.value(
        value: StatisticsController(),
      ),
      Provider<Telepathy>.value(value: telepathy),
      Provider<SoundPlayer>.value(value: player ?? _FakeSoundPlayer()),
    ],
  );
}

/// The switch whose accessible name is [label].
Finder _toggleLabelled(String label) => findSemanticsOwner(
      (SemanticsData data) =>
          data.flagsCollection.isToggled != Tristate.none &&
          data.label == label,
      description: 'switch "$label"',
    );

/// The slider whose accessible name is [label].
Finder _sliderLabelled(String label) => findSemanticsOwner(
      (SemanticsData data) =>
          data.flagsCollection.isSlider && data.label == label,
      description: 'slider "$label"',
    );

/// Opens the device selector labelled [label] and picks [option] from its
/// menu, the way a user changes devices.
Future<void> _selectDevice(
  WidgetTester tester,
  String label,
  String option,
) =>
    _selectOption(tester, find.text(label), option);

/// Opens the select containing [trigger] and picks [option] from its menu.
Future<void> _selectOption(
  WidgetTester tester,
  Finder trigger,
  String option,
) async {
  await tester.tap(buttonOf(trigger));
  await tester.pumpAndSettle();
  await tester.tap(find.text(option).hitTestable());
  await tester.pumpAndSettle();
}

class _FakeAudioDevices extends AudioDevices {
  List<AudioDevice> _inputDevices = [];
  List<AudioDevice> _outputDevices = [];
  bool _hasLoadedDevices = false;

  _FakeAudioDevices({required super.telepathy});

  @override
  List<AudioDevice> get inputDevices =>
      [const AudioDevice(name: 'Default', id: ''), ..._inputDevices];

  @override
  List<AudioDevice> get outputDevices =>
      [const AudioDevice(name: 'Default', id: ''), ..._outputDevices];

  @override
  bool get hasLoadedDevices => _hasLoadedDevices;

  void publish({
    List<AudioDevice>? inputDevices,
    List<AudioDevice>? outputDevices,
    bool? hasLoadedDevices,
  }) {
    _inputDevices = inputDevices ?? _inputDevices;
    _outputDevices = outputDevices ?? _outputDevices;
    _hasLoadedDevices = hasLoadedDevices ?? _hasLoadedDevices;
    notifyListeners();
  }

  bool updating = false;

  @override
  void pauseUpdates() => updating = false;

  @override
  void startUpdates() => updating = true;
}

class _FakeAudioSettingsController extends AudioSettingsController {
  _FakeAudioSettingsController() : super(options: SharedPreferencesAsync()) {
    outputVolume = 0;
    inputVolume = 0;
    soundVolume = -10;
    inputSensitivity = -16;
    useDenoise = true;
    denoiseModel = 'Vanilla';
    outputDeviceId = null;
    inputDeviceId = null;
  }
}

class _FakePreferencesController extends PreferencesController {
  _FakePreferencesController() : super(options: SharedPreferencesAsync()) {
    playCustomRingtones = true;
    customRingtoneFile = null;
    efficiencyMode = false;
  }
}

class _FakeNetworkSettingsController extends NetworkSettingsController {
  _FakeNetworkSettingsController() : super(options: SharedPreferencesAsync()) {
    codecConfig = const CodecConfig(
        enabled: true, vbr: true, residualBits: 5, vbrEffort: 0);
  }
}

class _FakeSoundPlayer implements SoundPlayer {
  final List<double> volumes = <double>[];

  @override
  bool get isDisposed => false;

  @override
  void dispose() {}

  @override
  ArcHost host() {
    throw UnimplementedError();
  }

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) {
    throw UnimplementedError();
  }

  final List<String?> outputDevices = <String?>[];

  @override
  Future<void> updateOutputDevice({String? deviceId}) async =>
      outputDevices.add(deviceId);

  @override
  void updateOutputVolume({required double volume}) => volumes.add(volume);
}

class _FakeTelepathy implements Telepathy {
  final Completer<void> _audioTestCompleter = Completer<void>();
  final List<bool> efficiencyModeCalls = <bool>[];
  final List<bool> denoiseCalls = <bool>[];

  @override
  bool get isDisposed => false;

  @override
  void dispose() {}

  @override
  bool answerCall({required int promptId, required bool accept}) => false;

  @override
  Future<void> audioTest() {
    audioTests++;
    return _audioTestCompleter.future;
  }

  int audioTests = 0;

  void completeAudioTestError() {
    _audioTestCompleter.completeError(
      const DartError(message: 'microphone unavailable'),
    );
  }

  @override
  ChatMessage buildChat({
    required Contact contact,
    required String text,
    required List<(String, Uint8List)> attachments,
  }) {
    throw UnimplementedError();
  }

  int endedCalls = 0;

  /// Holds the answer to [endCall] after the audio test it ended is over.
  Future<void>? endCallAnswer;

  @override
  Future<void> endCall({int? callId}) async {
    endedCalls++;
    if (audioTests > 0 && !_audioTestCompleter.isCompleted) {
      _audioTestCompleter.complete();
    }
    await endCallAnswer;
  }

  @override
  Future<int?> joinRoom({
    required List<String> memberStrings,
    required StartOperation operation,
  }) async =>
      null;

  @override
  Future<(List<AudioDevice>, List<AudioDevice>)> listDevices() async =>
      (<AudioDevice>[], <AudioDevice>[]);

  @override
  StartOperation newStartOperation() => throw UnimplementedError();

  @override
  void pauseStatistics() {}

  @override
  NetworkSettings networkSettings() =>
      const NetworkSettings(listenPort: 0, bindAddresses: <String>['0.0.0.0']);

  @override
  Future<AppliedNetworkSettings> applyNetworkSettings(
          {required NetworkSettings settings}) async =>
      AppliedNetworkSettings(settings: settings);

  final List<CodecConfig> codecConfigs = <CodecConfig>[];

  @override
  void setCodecConfig({required CodecConfig config}) =>
      codecConfigs.add(config);

  @override
  Future<void> restartManager() async {}

  @override
  Future<PreparedIdentitySwitch> prepareIdentitySwitch(
          {required List<int> targetKey,
          required List<Contact> targetContacts,
          required List<String> targetBlocked}) async =>
      throw UnimplementedError();

  @override
  void resumeStatistics() {}

  @override
  Future<void> sendChat({required ChatMessage message}) async {}

  @override
  void setContactOutputVolume({required Contact contact}) {}

  @override
  void setDeafened({required bool deafened}) {}

  @override
  void setDenoise({required bool denoise}) => denoiseCalls.add(denoise);

  @override
  void setEfficiencyMode({required bool enabled}) =>
      efficiencyModeCalls.add(enabled);

  @override
  Future<void> setIdentity(
      {required List<int> key,
      required List<Contact> contacts,
      required List<String> blocked}) async {}

  @override
  void updateContact({required Contact contact}) {}

  final List<String?> inputDevices = <String?>[];

  @override
  Future<void> setInputDevice({String? deviceId}) async =>
      inputDevices.add(deviceId);

  @override
  void setInputVolume({required double decibel}) {}

  /// The noise suppression models handed over, null for the built-in one.
  final List<Uint8List?> models = <Uint8List?>[];

  @override
  Future<void> setModel({Uint8List? model}) async {
    await modelAnswer;
    if (refusedModel case final DartError error when model != null) throw error;
    models.add(model);
  }

  /// Why the core cannot use a model that is not built in.
  DartError? refusedModel;

  /// What the core waits for before it answers.
  Future<void>? modelAnswer;

  @override
  void setMuted({required bool muted}) {}

  final List<String?> outputDevices = <String?>[];

  @override
  Future<void> setOutputDevice({String? deviceId}) async =>
      outputDevices.add(deviceId);

  @override
  void setOutputVolume({required double decibel}) {}

  final List<bool> playCustomRingtoneCalls = <bool>[];

  @override
  void setPlayCustomRingtones({required bool play}) =>
      playCustomRingtoneCalls.add(play);

  @override
  void setRmsThreshold({required double decimal}) {}

  @override
  void setCustomRingtone({Uint8List? ringtone}) {}

  @override
  Future<void> shutdown() async {}

  @override
  Future<int?> startCall({
    required Contact contact,
    required StartOperation operation,
  }) async =>
      null;

  @override
  Future<void> startManager() async {}

  @override
  Future<VideoStartOutcome> requestVideoSource({
    required Contact contact,
    required VideoSource source,
  }) async =>
      const VideoStartOutcome.noSession();

  @override
  Future<VideoStopOutcome> stopVideoSource({
    required VideoSessionIdentity identity,
  }) async =>
      VideoStopOutcome.notFound;

  @override
  Future<void> startSession({required Contact contact}) async {}

  @override
  Future<void> stopSession({required Contact contact}) async {}

  @override
  Future<void> blockPeer({required String peerId}) async {}

  @override
  void unblockPeer({required String peerId}) {}
}
