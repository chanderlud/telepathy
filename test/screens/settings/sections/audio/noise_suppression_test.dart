import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/core/types.dart';

import '../../../../support/control_finders.dart';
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

  testWidgets('a noise suppression model is loaded and handed to the backend',
      (WidgetTester tester) async {
    final telepathy = FakeTelepathy();
    final settings = FakeAudioSettingsController();
    await pumpAudioSettings(
        tester, FakeAudioDevices(telepathy: telepathy), settings);
    // Asset loads would otherwise never finish inside the fake clock.
    final TestDefaultBinaryMessenger messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMessageHandler('flutter/assets',
        (ByteData? message) async {
      final String key = utf8.decode(message!.buffer.asUint8List());
      return ByteData.sublistView(File(key).readAsBytesSync());
    });
    addTearDown(() => messenger.setMockMessageHandler('flutter/assets', null));

    await selectOption(tester, find.text('Vanilla'), 'Hogwash');
    expect(settings.denoiseModel, 'Hogwash');
    expect(telepathy.denoiseCalls, <bool>[true]);
    expect(telepathy.models.single,
        File('assets/models/Hogwash.rnn').readAsBytesSync());

    await selectOption(tester, find.text('Hogwash'), 'Vanilla');
    expect(telepathy.models.last, isNull,
        reason: 'no model selects the built-in one');
  });

  group('a noise suppression model that cannot be used', () {
    late FakeTelepathy telepathy;
    late FakeAudioSettingsController settings;
    final Finder error = find.text('Could Not Use Noise Suppression Model');

    Future<void> open(WidgetTester tester) async {
      telepathy = FakeTelepathy()
        ..refusedModel = const DartError(message: 'invalid model');
      settings = FakeAudioSettingsController();
      await pumpAudioSettings(
          tester, FakeAudioDevices(telepathy: telepathy), settings);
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

      await selectOption(tester, find.text('Vanilla'), 'Hogwash');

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
      await selectOption(tester, find.text('Vanilla'), 'Off');

      await selectOption(tester, find.text('Off'), 'Hogwash');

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
      await selectOption(tester, find.text('Vanilla'), 'Hogwash');

      await tester.pumpWidget(const SizedBox());
      parsing.complete();
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(settings.denoiseModel, 'Vanilla');
    });
  });

  testWidgets('noise suppression select turns denoise off and back on',
      (WidgetTester tester) async {
    final telepathy = FakeTelepathy();
    final audioDevices = FakeAudioDevices(telepathy: telepathy);
    final settings = FakeAudioSettingsController();

    await pumpAudioSettings(tester, audioDevices, settings);
    audioDevices.publish(hasLoadedDevices: true);
    await tester.pump();

    await selectOption(tester, find.text('Vanilla'), 'Off');
    expect(settings.useDenoise, isFalse);
    expect(telepathy.denoiseCalls, <bool>[false]);
    expect(await SharedPreferencesAsync().getBool('useDenoise'), isFalse);
    expect(find.text('Vanilla'), findsNothing,
        reason: 'the closed select shows only the new choice');

    await selectOption(tester, find.text('Off'), 'Vanilla');
    expect(settings.useDenoise, isTrue);
    expect(settings.denoiseModel, 'Vanilla');
    expect(telepathy.denoiseCalls, <bool>[false, true]);
    expect(await SharedPreferencesAsync().getString('denoiseModel'), 'Vanilla');
  });
}
