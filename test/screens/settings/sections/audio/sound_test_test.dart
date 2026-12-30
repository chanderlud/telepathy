import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/screens/settings/sections/audio/audio_settings.dart';

import '../../../../support/control_finders.dart';
import '../../../../support/fake_contact.dart';
import '../../../../support/platform/microphone_permission.dart';
import '../../../../support/test_page.dart';
import 'support/audio_settings_page.dart';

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
    final telepathy = FakeTelepathy();
    final stateController = StateController();
    final audioSettingsController = FakeAudioSettingsController();

    final audioDevices = FakeAudioDevices(telepathy: telepathy);
    final preferencesController = FakePreferencesController();
    final networkSettingsController = FakeNetworkSettingsController();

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
        Provider<SoundPlayer>.value(value: FakeSoundPlayer()),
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
    await pumpAudioSettings(
      tester,
      FakeAudioDevices(telepathy: FakeTelepathy()),
      FakeAudioSettingsController(),
    );
    expect(microphone.requests, 0);

    await tester.tap(buttonOf(find.text('Sound Test')));
    await tester.pumpAndSettle();

    expect(microphone.requests, 1);
    expect(find.text('Error in Audio Test'), findsOneWidget);
    expect(find.textContaining('needs the microphone'), findsOneWidget);
    expect(buttonOf(find.text('End Test')), findsNothing);
  }, variant: askingPlatforms);

  group('Sound Test', () {
    late FakeTelepathy telepathy;
    late StateController state;

    Future<void> open(WidgetTester tester) async {
      telepathy = FakeTelepathy();
      state = StateController();
      await pumpAudioSettings(
        tester,
        FakeAudioDevices(telepathy: telepathy),
        FakeAudioSettingsController(),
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
}
