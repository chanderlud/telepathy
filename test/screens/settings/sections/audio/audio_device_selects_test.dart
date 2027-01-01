import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../support/control_finders.dart';
import '../../../../support/fake_contact.dart';
import '../../../../support/platform/microphone_permission.dart';
import 'support/audio_settings_page.dart';

void main() {
  setUp(() {
    FakeMicrophonePermission().install();
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets('does not warn before first refresh or for available selections',
      (WidgetTester tester) async {
    final audioDevices = FakeAudioDevices(telepathy: FakeTelepathy());
    final settings = FakeAudioSettingsController()
      ..inputDeviceId = 'input-1'
      ..outputDeviceId = null;

    await pumpAudioSettings(tester, audioDevices, settings);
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
    final audioDevices = FakeAudioDevices(telepathy: FakeTelepathy());
    final settings = FakeAudioSettingsController()
      ..inputDeviceId = 'input-missing'
      ..outputDeviceId = 'output-missing';

    await pumpAudioSettings(tester, audioDevices, settings);
    audioDevices.publish(hasLoadedDevices: true);
    await tester.pump();

    expect(find.text('Selected input device is unavailable'), findsOneWidget);
    expect(find.text('Selected output device is unavailable'), findsOneWidget);
  });

  testWidgets('removes warning after selecting an available device or Default',
      (WidgetTester tester) async {
    final audioDevices = FakeAudioDevices(telepathy: FakeTelepathy());
    final settings = FakeAudioSettingsController()
      ..inputDeviceId = 'missing-input'
      ..outputDeviceId = 'missing-output';

    await pumpAudioSettings(tester, audioDevices, settings);
    audioDevices.publish(
      inputDevices: const [AudioDevice(name: 'Desk Mic', id: 'input-1')],
      hasLoadedDevices: true,
    );
    await tester.pump();

    await selectDevice(tester, 'Input Device', 'Desk Mic');
    await selectDevice(tester, 'Output Device', 'Default');
    expect(settings.inputDeviceId, 'input-1');
    expect(settings.outputDeviceId, isNull,
        reason: 'Default is stored as no explicit device');

    expect(find.text('Selected input device is unavailable'), findsNothing);
    expect(find.text('Selected output device is unavailable'), findsNothing);
  });

  testWidgets('a chosen device is used at once, and Default means none',
      (WidgetTester tester) async {
    final telepathy = FakeTelepathy();
    final player = FakeSoundPlayer();
    final audioDevices = FakeAudioDevices(telepathy: telepathy);
    await pumpAudioSettings(tester, audioDevices, FakeAudioSettingsController(),
        player: player);
    audioDevices.publish(
      inputDevices: const [AudioDevice(name: 'Desk Mic', id: 'input-1')],
      outputDevices: const [AudioDevice(name: 'Headset', id: 'output-1')],
      hasLoadedDevices: true,
    );
    await tester.pump();

    await selectDevice(tester, 'Input Device', 'Desk Mic');
    await selectDevice(tester, 'Output Device', 'Headset');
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

  testWidgets('an in-call switch shows the old device until the new one opens',
      (WidgetTester tester) async {
    final opening = Completer<void>();
    final telepathy = FakeTelepathy()..inputDeviceAnswer = opening.future;
    final settings = FakeAudioSettingsController();
    final state = StateController()
      ..setAcceptedCall(FakeContact(id: 'riley', contactNickname: 'Riley'), 2)
      ..promotePendingCall();
    final devices = FakeAudioDevices(telepathy: telepathy)
      ..publish(
        inputDevices: const [AudioDevice(name: 'Desk Mic', id: 'input-1')],
        hasLoadedDevices: true,
      );
    await pumpAudioSettings(tester, devices, settings, stateController: state);

    await selectDevice(tester, 'Input Device', 'Desk Mic');
    expect(telepathy.inputDevices, ['input-1']);
    expect(semanticsLabelled('Input Device'), isSemantics(value: 'Default'));
    expect(find.text('Switching to Desk Mic…'), findsOneWidget);
    expect(await SharedPreferencesAsync().getString('inputDeviceId'), isNull);

    opening.complete();
    await tester.pumpAndSettle();

    expect(semanticsLabelled('Input Device'), isSemantics(value: 'Desk Mic'));
    expect(find.text('Switching to Desk Mic…'), findsNothing);
    expect(
        await SharedPreferencesAsync().getString('inputDeviceId'), 'input-1');
    expect(state.hasLiveCall, isTrue);
  });

  testWidgets('a failed output switch keeps the current device and can retry',
      (WidgetTester tester) async {
    final opening = Completer<void>();
    final telepathy = FakeTelepathy()..outputDeviceAnswer = opening.future;
    final player = FakeSoundPlayer();
    final settings = FakeAudioSettingsController();
    final state = StateController()..setInAudioTest(true);
    final devices = FakeAudioDevices(telepathy: telepathy)
      ..publish(
        outputDevices: const [AudioDevice(name: 'Headset', id: 'output-1')],
        hasLoadedDevices: true,
      );
    await pumpAudioSettings(tester, devices, settings,
        stateController: state, player: player);

    await selectDevice(tester, 'Output Device', 'Headset');
    opening.completeError(const DartError(message: 'device busy'));
    await tester.pumpAndSettle();

    final error = find.textContaining('Could not switch to Headset');
    expect(error, findsOneWidget);
    expect(semanticsLabelled('Output Device'), isSemantics(value: 'Default'));
    expect(await SharedPreferencesAsync().getString('outputDeviceId'), isNull);
    expect(player.outputDevices, isEmpty);
    expect(state.inAudioTest, isTrue);

    telepathy.outputDeviceAnswer = null;
    await selectDevice(tester, 'Output Device', 'Headset');
    expect(error, findsNothing);
    expect(semanticsLabelled('Output Device'), isSemantics(value: 'Headset'));
    expect(player.outputDevices, ['output-1']);
  });

  testWidgets('a device that is chosen or renamed elsewhere shows here',
      (WidgetTester tester) async {
    final audioDevices = FakeAudioDevices(telepathy: FakeTelepathy());
    final settings = FakeAudioSettingsController();
    await pumpAudioSettings(tester, audioDevices, settings);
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

  testWidgets('devices are looked up only while the page shows',
      (WidgetTester tester) async {
    final audioDevices = FakeAudioDevices(telepathy: FakeTelepathy());
    await pumpAudioSettings(
        tester, audioDevices, FakeAudioSettingsController());
    expect(audioDevices.updating, isTrue);

    await tester.pumpWidget(const SizedBox.shrink());
    expect(audioDevices.updating, isFalse);
  });

  testWidgets('removes warning when original device reappears',
      (WidgetTester tester) async {
    final audioDevices = FakeAudioDevices(telepathy: FakeTelepathy());
    final settings = FakeAudioSettingsController()..inputDeviceId = 'input-1';

    await pumpAudioSettings(tester, audioDevices, settings);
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
    final audioDevices = FakeAudioDevices(telepathy: FakeTelepathy());
    final settings = FakeAudioSettingsController();

    await pumpAudioSettings(tester, audioDevices, settings);
    audioDevices.publish(
      outputDevices: const [speakers, headphones],
      hasLoadedDevices: true,
    );
    await tester.pump();
    await selectDevice(tester, 'Output Device', headphones.name);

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
    final audioDevices = FakeAudioDevices(telepathy: FakeTelepathy());
    final settings = FakeAudioSettingsController()
      ..inputDeviceId = 'alsa:hw:CARD=Microphones,DEV=0';

    await pumpAudioSettings(tester, audioDevices, settings);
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
}
