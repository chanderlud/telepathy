import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/room_widget.dart';

import '../../../support/fake_contact.dart';
import '../../../support/platform/microphone_permission.dart';
import 'support/call_target_harness.dart';
import 'support/recording_telepathy.dart';
import 'support/sound_players.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late FakeMicrophonePermission microphone;

  setUp(() => microphone = FakeMicrophonePermission()..install());

  tearDown(() {
    outgoingSoundHandle?.cancel();
    otherSoundHandle?.cancel();
    outgoingSoundHandle = null;
    otherSoundHandle = null;
    rootBundle.clear();
    SharedPreferencesAsyncPlatform.instance = null;
  });

  group('The service that carries a call on a phone', () {
    late FakeSoundHandle handle;
    late FakeSoundPlayer player;
    late RecordingTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late FakeContact alice;

    setUp(() async {
      FlutterSecureStorage.setMockInitialValues(<String, String>{});
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      handle = FakeSoundHandle();
      player = FakeSoundPlayer(handle);
      telepathy = RecordingTelepathy();
      stateController = StateController();
      profilesController = await seededProfilesController();
      alice = FakeContact(
        id: 'contact-alice-id',
        contactNickname: 'Alice Ng',
      );
      markContactConnected(stateController, alice);
    });

    testWidgets(
        'the backend waits for foreground audio and cleans up a failed call',
        (tester) async {
      final ready = Completer<void>();
      microphone.start = ready.future;
      await tester.pumpWidget(callTargetHarness(
        stateController: stateController,
        profilesController: profilesController,
        telepathy: telepathy,
        player: player,
        child: ContactWidget(contact: alice),
      ));
      await tester.tap(callButton);
      await tester.pump();
      expect(microphone.calls.single.method, 'start');
      expect(telepathy.startCallContacts, isEmpty);

      ready.complete();
      await tester.pump();
      expect(telepathy.startCallContacts, [alice]);
      telepathy.startCallCallers.single
          .completeError(const DartError(message: 'Connection lost'));
      await tester.pumpAndSettle();
      expect(microphone.calls.map((c) => c.method), ['start', 'stop']);
      expect(stateController.hasLiveCall, isFalse);
      await tester.pump(const Duration(seconds: 1));
    }, variant: mobileApps);

    testWidgets('a failed service start never opens the microphone',
        (tester) async {
      final ready = Completer<void>();
      microphone.start = ready.future;
      await tester.pumpWidget(callTargetHarness(
        stateController: stateController,
        profilesController: profilesController,
        telepathy: telepathy,
        player: player,
        child: ContactWidget(contact: alice),
      ));
      await tester.tap(callButton);
      await tester.pump();
      ready.completeError(PlatformException(code: 'unavailable'));
      await tester.pumpAndSettle();
      expect(telepathy.startCallContacts, isEmpty);
      expect(stateController.hasLiveCall, isFalse);
      expect(microphone.calls.map((c) => c.method), ['start', 'stop']);
      expect(find.textContaining('Could not start call audio'), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
    }, variant: mobileApps);

    testWidgets(
        'a cancelled start keeps the service until native hang-up completes',
        (tester) async {
      final ending = telepathy.endCallCompleter = Completer<void>();
      await tester.pumpWidget(callTargetHarness(
        stateController: stateController,
        profilesController: profilesController,
        telepathy: telepathy,
        player: player,
        child: ContactWidget(contact: alice),
      ));
      await tester.tap(callButton);
      await tester.pump();
      final hangUp =
          microphone.hangUp(microphone.calls.single.arguments as int);
      await tester.pump();
      expect(telepathy.startOperations.single.cancelled, isTrue);
      telepathy.startCallCallers.single.complete();
      await tester.pump();
      expect(stateController.callLifecycle, CallLifecycle.ending);
      expect(microphone.calls.single.method, 'start');
      ending.complete();
      await hangUp;
      await tester.pump(const Duration(seconds: 1));
      expect(stateController.hasLiveCall, isFalse);
      expect(microphone.calls.last.method, 'stop');
    }, variant: mobileApps);

    for (final (String what, void Function(FakeMicrophonePermission) answer)
        in <(String, void Function(FakeMicrophonePermission))>[
      ('refused', (m) => m.notifications = PermissionStatus.denied),
      (
        'refused for good',
        (m) => m.notifications = PermissionStatus.permanentlyDenied
      ),
      ('allowed', (m) => m.notifications = PermissionStatus.granted),
      (
        'not asked because the system failed to',
        (m) => m.notificationFailure = PlatformException(
            code: 'PermissionHandler.PermissionManager',
            message: 'Unable to detect current Android Activity.')
      ),
    ]) {
      testWidgets('a call starts with notifications $what',
          (WidgetTester tester) async {
        stubOutgoingRingtone(tester);
        answer(microphone);
        await tester.pumpWidget(callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ));

        await tester.tap(callButton);
        await flushAsync(tester);

        expect(microphone.notificationRequests, 1);
        expect(microphone.calls.single.method, 'start');
        expect(telepathy.startCallContacts, [alice]);
        expect(find.text('Call failed'), findsNothing);
        telepathy.startCallCallers.single.complete(1);
        await flushAsync(tester);
        expect(stateController.callLifecycle, CallLifecycle.connecting);
      }, variant: TargetPlatformVariant.only(TargetPlatform.android));
    }

    testWidgets('the call after a hang-up gets a service of its own',
        (WidgetTester tester) async {
      stubOutgoingRingtone(tester);
      await tester.pumpWidget(callTargetHarness(
        stateController: stateController,
        profilesController: profilesController,
        telepathy: telepathy,
        player: player,
        child: ContactWidget(contact: alice),
      ));
      await tester.tap(callButton);
      await flushAsync(tester);
      telepathy.startCallCallers.single.complete(1);
      await flushAsync(tester);
      final int first = microphone.calls.single.arguments as int;

      await tester.tap(find.bySemanticsLabel('End call icon'));
      await flushAsync(tester);
      // The pause after a call, in which the app starts no other.
      await tester.pump(const Duration(seconds: 1));
      await tester.tap(callButton);
      await flushAsync(tester);
      telepathy.startCallCallers.last.complete(2);
      await flushAsync(tester);

      expect(microphone.calls.map((c) => c.method), ['start', 'stop', 'start']);
      final int second = microphone.calls.last.arguments as int;
      expect(microphone.calls[1].arguments, first);
      expect(second, isNot(first));

      // The first call's notification can still be pressed for a moment.
      await microphone.hangUp(first);
      await flushAsync(tester);
      expect(stateController.callId, 2);
      expect(telepathy.endedCallIds, [1]);
    }, variant: mobileApps);

    testWidgets('a room on a phone is left from its notification',
        (WidgetTester tester) async {
      final alpha = Room(
        id: 'room-alpha',
        peerIds: const ['peer-1', 'peer-2'],
        nickname: 'Alpha Room',
      );
      stubOutgoingRingtone(tester);
      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(room: alpha),
        ),
      );
      await tester.tap(callButton);
      await tester.pump();
      telepathy.joinRoomCallers.single.complete(1);
      await flushAsync(tester);

      await microphone.hangUp(microphone.calls.single.arguments as int);
      await tester.pump(const Duration(seconds: 1));
      expect(telepathy.endedCallIds, [1]);
      expect(microphone.calls.last.method, 'stop');
      expect(stateController.hasLiveCall, isFalse);
    }, variant: mobileApps);
  });
}
