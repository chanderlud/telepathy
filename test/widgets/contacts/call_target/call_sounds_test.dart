import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/audio/audio_settings_controller.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/widgets/call/call_controls.dart';
import 'package:telepathy/widgets/call/room_details_widget.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/room_widget.dart';

import '../../../support/control_finders.dart';
import '../../../support/fake_contact.dart';
import '../../../support/platform/microphone_permission.dart';
import 'support/call_target_harness.dart';
import 'support/recording_telepathy.dart';
import 'support/sound_players.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() => FakeMicrophonePermission().install());

  tearDown(() {
    outgoingSoundHandle?.cancel();
    otherSoundHandle?.cancel();
    outgoingSoundHandle = null;
    otherSoundHandle = null;
    rootBundle.clear();
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets(
      'playSoundEffect returns null and logs DartError context when sound playback fails',
      (WidgetTester _) async {
    final ThrowingSoundPlayer player = ThrowingSoundPlayer(
      'SoundPlayer.play failed for outgoing ringtone while output device is locked',
    );
    final int originalLogCount = console.logs.length;

    addTearDown(() {
      console.logs.removeRange(originalLogCount, console.logs.length);
    });

    final FlutterSoundHandle? handle = await playSoundEffect(
      player: player,
      bytes: <int>[1, 2, 3],
      sound: 'outgoing ringtone',
    );

    expect(handle, isNull,
        reason: 'DartError playback failures must surface as null handles');
    expect(player.playCalls, 1,
        reason: 'helper must still attempt playback once');
    expect(console.logs, hasLength(originalLogCount + 1),
        reason: 'failure path must emit exactly one console error');

    final Log log = console.logs.last;
    expect(log.type, 'error');
    expect(log.message,
        'Failed to play outgoing ringtone sound: SoundPlayer.play failed for outgoing ringtone while output device is locked');
    expect(log.message, contains('outgoing ringtone'));
    expect(
        log.message,
        contains(
            'SoundPlayer.play failed for outgoing ringtone while output device is locked'));
  });

  group('Optional call sounds do not block controls', () {
    late RecordingTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late Room alpha;

    setUp(() async {
      FlutterSecureStorage.setMockInitialValues(<String, String>{});
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      telepathy = RecordingTelepathy();
      stateController = StateController();
      profilesController = await seededProfilesController();
      alpha = Room(
        id: 'room-hangup-regression',
        peerIds: const <String>['peer-alpha', 'peer-bravo'],
        nickname: 'Hangup Regression Room',
      );
    });

    testWidgets('every End button ends the call on screen by its id',
        (WidgetTester tester) async {
      stubOutgoingRingtone(tester);
      final ProfilesController seededProfilesController =
          await seedActiveProfile();
      final Contact contact =
          FakeContact(id: 'contact-ines', contactNickname: 'Inês Álvarez');
      void inRoom(int callId) {
        stateController.setPendingRoom(alpha);
        expect(stateController.takesEventOf(callId), isTrue);
        stateController.promotePendingCall();
      }

      final List<(int, void Function(int), Widget)> screens =
          <(int, void Function(int), Widget)>[
        (
          7,
          (int callId) => stateController.setAcceptedCall(contact, callId),
          ContactWidget(contact: contact)
        ),
        (8, inRoom, RoomWidget(room: alpha)),
        (9, inRoom, const RoomDetailsWidget()),
      ];
      for (final (int callId, void Function(int) show, Widget screen)
          in screens) {
        show(callId);
        await tester.pumpWidget(callTargetHarness(
          stateController: stateController,
          profilesController: seededProfilesController,
          telepathy: telepathy,
          player: FakeSoundPlayer(FakeSoundHandle()),
          child: screen,
        ));
        await tester.tap(find.bySemanticsLabel('End call icon'),
            warnIfMissed: false);
        await flushAsync(tester);
        expect(stateController.callLifecycle, CallLifecycle.idle);
        await tester.pump(const Duration(seconds: 1));
      }

      expect(telepathy.endedCallIds, <int?>[7, 8, 9]);
    });

    testWidgets('a call that ends while its sound loads leaves the next silent',
        (WidgetTester tester) async {
      final sound = Completer<ByteData>();
      tester.binding.defaultBinaryMessenger.setMockMessageHandler(
          'flutter/assets', (ByteData? _) => sound.future);
      final player = ControlledSoundPlayer(FakeSoundHandle());
      final Contact contact =
          FakeContact(id: 'contact-ines', contactNickname: 'Inês Álvarez');
      markContactConnected(stateController, contact);
      await tester.pumpWidget(callTargetHarness(
        stateController: stateController,
        profilesController: profilesController,
        telepathy: telepathy,
        player: player,
        child: ContactWidget(contact: contact),
      ));
      await tester.tap(callButton);
      await flushAsync(tester);
      telepathy.startCallCallers.single.complete(5);
      await flushAsync(tester);

      stateController.endOfCall();
      stateController.setAcceptedCall(contact, 6);
      sound.complete(ByteData(0));
      await flushAsync(tester);

      expect(player.playCalls, 0, reason: 'call 6 came in, so nothing rings');
      await tester.pump(const Duration(seconds: 1));
    }, variant: TargetPlatformVariant.desktop());

    testWidgets('the end of a call is not heard over the call that follows',
        (WidgetTester tester) async {
      final ProfilesController seededProfilesController =
          await seedActiveProfile();
      final Contact contact =
          FakeContact(id: 'contact-ines', contactNickname: 'Inês Álvarez');
      for (final Widget screen in <Widget>[
        ContactWidget(contact: contact),
        RoomWidget(room: alpha),
        const RoomDetailsWidget(),
      ]) {
        // Loading the sound and starting it both take time.
        for (final bool whileLoading in <bool>[true, false]) {
          rootBundle.clear();
          final Completer<ByteData> sound = Completer<ByteData>();
          tester.binding.defaultBinaryMessenger.setMockMessageHandler(
              'flutter/assets', (ByteData? _) => sound.future);
          final FakeSoundHandle handle = FakeSoundHandle();
          final ControlledSoundPlayer player = ControlledSoundPlayer(handle);
          if (screen is ContactWidget) {
            stateController.setAcceptedCall(contact, 1);
          } else {
            stateController.setPendingRoom(alpha);
          }
          stateController.promotePendingCall();
          await tester.pumpWidget(callTargetHarness(
            stateController: stateController,
            profilesController: seededProfilesController,
            telepathy: telepathy,
            player: player,
            child: screen,
          ));
          await tester.tap(find.bySemanticsLabel('End call icon'),
              warnIfMissed: false);
          await flushAsync(tester);

          if (!whileLoading) {
            sound.complete(ByteData(0));
            await flushAsync(tester);
            expect(player.playCalls, 1);
          }
          stateController.setAcceptedCall(contact, 2);
          if (whileLoading) sound.complete(ByteData(0));
          await flushAsync(tester);
          player.complete();
          await flushAsync(tester);

          expect(player.playCalls, whileLoading ? 0 : 1,
              reason: '$screen, loading: $whileLoading');
          expect(handle.cancelCalls, whileLoading ? 0 : 1);
          stateController.endOfCall();
          await tester.pump(const Duration(seconds: 1));
        }
      }
    });

    testWidgets('a locked output device does not stop room end cleanup',
        (WidgetTester tester) async {
      stubOutgoingRingtone(tester);
      final ProfilesController seededProfilesController =
          await seedActiveProfile();
      final endCallCompleter = Completer<void>();
      final ControlledSoundPlayer controlledPlayer =
          ControlledSoundPlayer(FakeSoundHandle());
      telepathy.endCallCompleter = endCallCompleter;
      stateController.setActiveRoom(alpha);
      addTearDown(() {
        if (!endCallCompleter.isCompleted) {
          endCallCompleter.complete();
        }
      });
      addTearDown(controlledPlayer.complete);

      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: seededProfilesController,
          telepathy: telepathy,
          player: controlledPlayer,
          child: const RoomDetailsWidget(),
        ),
      );

      await tester.tap(
        find.bySemanticsLabel('End call icon'),
        warnIfMissed: false,
      );
      await tester.pump();

      expect(telepathy.endCallCalls, 1);
      expect(stateController.callLifecycle, CallLifecycle.ending);
      expect(stateController.activeRoom, same(alpha));
      expect(controlledPlayer.playCalls, 0,
          reason: 'call-ended playback must wait for backend teardown');

      endCallCompleter.complete();
      await flushAsync(tester);

      expect(controlledPlayer.playCalls, 1,
          reason: 'call-ended playback must start after room teardown');
      expect(stateController.activeRoom, isNull,
          reason: 'backend-confirmed hangup must clear the active room');
      expect(stateController.status, 'Inactive');
      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(stateController.blockAudioChanges, isFalse,
          reason: 'room teardown must release the audio settings gate');

      controlledPlayer.completeError(const DartError(
        message: 'output device is locked',
      ));
      await flushAsync(tester);

      expect(stateController.activeRoom, isNull,
          reason: 'optional playback failure must not restore room state');
      expect(stateController.callLifecycle, CallLifecycle.idle);
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets('hangup keeps teardown gate closed until backend confirms',
        (WidgetTester tester) async {
      stubOutgoingRingtone(tester);
      final ProfilesController seededProfilesController =
          await seedActiveProfile();
      final endCallCompleter = Completer<void>();
      final ControlledSoundPlayer controlledPlayer =
          ControlledSoundPlayer(FakeSoundHandle());
      telepathy.endCallCompleter = endCallCompleter;
      stateController.setActiveRoom(alpha);
      addTearDown(() {
        if (!endCallCompleter.isCompleted) {
          endCallCompleter.complete();
        }
      });
      addTearDown(controlledPlayer.complete);

      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: seededProfilesController,
          telepathy: telepathy,
          player: controlledPlayer,
          child: const RoomDetailsWidget(),
        ),
      );

      await tester.tap(
        find.bySemanticsLabel('End call icon'),
        warnIfMissed: false,
      );
      await tester.pump();

      expect(telepathy.endCallCalls, 1);
      expect(stateController.callLifecycle, CallLifecycle.ending);
      expect(stateController.blockAudioChanges, isTrue,
          reason: 'audio changes must remain blocked during backend hangup');
      expect(stateController.activeRoom, same(alpha));
      expect(controlledPlayer.playCalls, 0,
          reason: 'playback must not begin before backend confirms teardown');

      endCallCompleter.complete();
      await flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(stateController.activeRoom, isNull);
      expect(stateController.blockAudioChanges, isFalse,
          reason:
              'audio changes must unblock after backend-confirmed teardown');
      expect(controlledPlayer.playCalls, 1);

      controlledPlayer.complete();
      await flushAsync(tester);
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets('a locked output device does not stop mute state or backend',
        (WidgetTester tester) async {
      stubOutgoingRingtone(tester);
      final audioSettings = AudioSettingsController(
        options: SharedPreferencesAsync(),
      );
      await audioSettings.init();
      final ThrowingSoundPlayer throwingPlayer = ThrowingSoundPlayer(
        'SoundPlayer.play failed for mute sound while output device is locked',
      );

      await tester.pumpWidget(
        ChangeNotifierProvider<AudioSettingsController>.value(
          value: audioSettings,
          child: callTargetHarness(
            stateController: stateController,
            profilesController: profilesController,
            telepathy: telepathy,
            player: throwingPlayer,
            child: const CallControls(),
          ),
        ),
      );

      await tester.tap(buttonOf(svgIcon('Microphone')));
      await tester.pump();

      expect(throwingPlayer.playCalls, 1,
          reason: 'best-effort mute sound must attempt playback once');
      expect(stateController.isMuted, isTrue,
          reason: 'mute sound failure must not block muted state');
      expect(telepathy.mutedValues, [true],
          reason: 'mute sound failure must not block setMuted');
    });

    testWidgets('a locked output device does not stop deafen state or backend',
        (WidgetTester tester) async {
      stubOutgoingRingtone(tester);
      final audioSettings = AudioSettingsController(
        options: SharedPreferencesAsync(),
      );
      await audioSettings.init();
      final ThrowingSoundPlayer throwingPlayer = ThrowingSoundPlayer(
        'SoundPlayer.play failed for deafen sound while output device is locked',
      );

      await tester.pumpWidget(
        ChangeNotifierProvider<AudioSettingsController>.value(
          value: audioSettings,
          child: callTargetHarness(
            stateController: stateController,
            profilesController: profilesController,
            telepathy: telepathy,
            player: throwingPlayer,
            child: const CallControls(),
          ),
        ),
      );

      await tester.tap(buttonOf(svgIcon('Speaker')));
      await tester.pump();

      expect(throwingPlayer.playCalls, 1,
          reason: 'best-effort deafen sound must attempt playback once');
      expect(stateController.isDeafened, isTrue,
          reason: 'deafen sound failure must not block deafened state');
      expect(stateController.isMuted, isTrue,
          reason: 'deafen sound failure must retain enforced mute state');
      expect(telepathy.deafenedValues, [true],
          reason: 'deafen sound failure must not block setDeafened');
      expect(telepathy.mutedValues, [true],
          reason: 'deafen sound failure must not block setMuted');
    });
  });
}
