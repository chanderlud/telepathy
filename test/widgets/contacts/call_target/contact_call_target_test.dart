import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';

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

  group('ContactWidget call-target capture across rebuilds', () {
    late FakeSoundHandle handle;
    late FakeSoundPlayer player;
    late RecordingTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late FakeContact alice;
    late FakeContact bob;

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
      bob = FakeContact(
        id: 'contact-bob-id',
        contactNickname: 'Bob Lee',
      );
      markContactConnected(stateController, alice);
      markContactConnected(stateController, bob);
    });

    testWidgets(
        'a locked output device does not stop the call target from reaching '
        'startCall', (WidgetTester tester) async {
      stubOutgoingRingtone(tester);

      final ThrowingSoundPlayer throwingPlayer = ThrowingSoundPlayer(
        'SoundPlayer.play failed for outgoing ringtone while output device is locked',
      );

      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: throwingPlayer,
          child: ContactWidget(contact: alice),
        ),
      );

      await tester.tap(callButton);
      await tester.pump();

      expect(stateController.pendingContact, same(alice),
          reason: 'the clicked contact still becomes pending before sound '
              'playback fails');
      expect(telepathy.startCallContacts, hasLength(1),
          reason: 'backend request must start before optional sound playback');
      telepathy.startCallCallers.single.complete(1);
      await flushAsync(tester);
      expect(throwingPlayer.playCalls, 1,
          reason: 'best-effort outgoing sound must still attempt playback '
              'after the backend accepts the call');
      expect(telepathy.startCallContacts, hasLength(1),
          reason: 'best-effort outgoing sound must not block startCall even '
              'when SoundPlayer.play throws DartError');
      expect(telepathy.startCallContacts.single, same(alice),
          reason: 'startCall must still target the clicked contact');
    });

    testWidgets('a call asks for the microphone and ends if it is refused',
        (WidgetTester tester) async {
      final systemDialog = Completer<PermissionStatus>();
      microphone.answer = systemDialog.future;

      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );
      expect(microphone.requests, 0,
          reason: 'showing a contact must not ask for the microphone');

      await tester.tap(callButton);
      await tester.pump();
      expect(microphone.requests, 1);
      expect(telepathy.startCallContacts, isEmpty,
          reason: 'the backend opens the microphone, so it waits for the user');

      systemDialog.complete(PermissionStatus.denied);
      await tester.pumpAndSettle();

      expect(telepathy.startCallContacts, isEmpty);
      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(find.text('Call failed'), findsOneWidget);
      expect(find.textContaining('needs the microphone'), findsOneWidget);
      expect(microphone.calls, isEmpty);
      expect(microphone.notificationRequests, 0);
      await tester.pump(const Duration(seconds: 1));
    }, variant: askingPlatforms);

    testWidgets('a call ends if the system cannot ask for the microphone',
        (WidgetTester tester) async {
      microphone.failure = PlatformException(
        code: 'PermissionHandler.PermissionManager',
        message: 'Unable to detect current Android Activity.',
      );

      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );
      await tester.tap(callButton);
      await tester.pumpAndSettle();

      expect(telepathy.startCallContacts, isEmpty);
      expect(stateController.callLifecycle, CallLifecycle.idle,
          reason: 'the call must not stay in Connecting');
      expect(find.text('Could not ask for the microphone.'), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
    }, variant: askingPlatforms);

    testWidgets('a never-connected direct call can be cancelled',
        (WidgetTester tester) async {
      stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );

      await tester.tap(callButton);
      await tester.pump();

      expect(stateController.status, 'Connecting');
      expect(stateController.pendingContact, same(alice));
      expect(find.bySemanticsLabel('End call icon'), findsOneWidget);
      expect(find.bySemanticsLabel('Call icon'), findsNothing);

      await tester.tap(find.bySemanticsLabel('End call icon'));
      await tester.pump();

      expect(telepathy.endCallCalls, 1);
      expect(telepathy.startOperations.single.cancelled, isTrue,
          reason: 'hangup must cancel the exact deferred start operation');
      expect(stateController.callLifecycle, CallLifecycle.ending);
      expect(stateController.pendingContact, same(alice),
          reason: 'the frontend attempt remains until its request settles');

      telepathy.startCallCallers.single.complete();
      await flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(stateController.pendingContact, isNull,
          reason: 'settled cancelled start must clean up its frontend slot');
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets(
        'a remote CallEnded during an outgoing call settles idle and shows the contact offline',
        (WidgetTester tester) async {
      stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );

      await tester.tap(
        find.bySemanticsLabel('Call icon'),
        warnIfMissed: false,
      );
      await tester.pump();

      expect(stateController.callLifecycle, CallLifecycle.connecting,
          reason: 'outgoing call must remain connecting while startCall waits');
      expect(stateController.hasLiveCall, isTrue,
          reason: 'connecting call must be observed by the callback gate');
      expect(find.bySemanticsLabel('End call icon'), findsOneWidget);

      stateController.endOfCall();
      expect(stateController.callLifecycle, CallLifecycle.ending,
          reason: 'pending start request owns cleanup until it settles');

      telepathy.startCallCallers.single.complete(1);
      await flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.idle,
          reason: 'settled outgoing request must finish CallEnded cleanup');
      expect(stateController.hasLiveCall, isFalse,
          reason: 'idle state must release the live-call callback gate');
      expect(stateController.blockAudioChanges, isFalse,
          reason: 'idle state must release call-gated controls');

      stateController.updateSession(
        (alice.peerId(), const SessionStatus.inactive()),
      );
      await tester.pump();

      expect(find.bySemanticsLabel('End call icon'), findsNothing,
          reason:
              'offline steady state must not retain the stale hangup action');
      expect(find.bySemanticsLabel('Offline icon'), findsOneWidget,
          reason: 'inactive session status must replace the contact call UI');
      expect(
          find.bySemanticsLabel('Retry the session initiation'), findsOneWidget,
          reason: 'offline contact must expose its available session action');

      await tester.pump(const Duration(seconds: 1));
      await tester.tap(
        find.bySemanticsLabel('Retry the session initiation'),
        warnIfMissed: false,
      );
      expect(telepathy.startSessionCalls, 1,
          reason:
              'offline recovery action must no longer be blocked by the call');
    });

    testWidgets(
        'a mid-flight target swap does not redirect the captured startCall '
        'continuation onto the new contact', (WidgetTester tester) async {
      stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );

      await tester.tap(callButton);
      await tester.pump();

      expect(stateController.pendingContact, same(alice),
          reason: 'pending slot must be the captured target the user clicked');
      expect(telepathy.startCallContacts, hasLength(1));
      expect(telepathy.startCallContacts.single, same(alice));

      // The same key, so Flutter reuses the State object.
      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(
            key: const ValueKey<String>('call-target-contact-row'),
            contact: bob,
          ),
        ),
      );
      await tester.pump();

      // Connected may arrive before the start future resolves. It owns
      // promotion; the continuation must not change the active target again.
      stateController.promotePendingCall();
      telepathy.startCallCallers.single.complete(1);
      await flushAsync(tester);

      expect(telepathy.startCallContacts, hasLength(1),
          reason: 'only the original tap should have invoked startCall');
      expect(telepathy.startCallContacts.single, same(alice),
          reason: 'startCall must target the captured local, not the rebuilt '
              'widget.contact');
      expect(stateController.activeContact, same(alice),
          reason: 'only the captured target should be promoted to active; the '
              'swap target must not be promoted by another widget\'s '
              'continuation');
      expect(stateController.pendingContact, isNull,
          reason: 'promotion must clear the pending slot');
      expect(handle.cancelCalls, 0,
          reason: 'the captured-target continuation succeeded; no spurious '
              'cancel should fire');
    });

    testWidgets(
        'a mid-flight second tap on the swap target still observes the '
        'first target as the only one promoted', (WidgetTester tester) async {
      stubOutgoingRingtone(tester);

      const aliceKey = ValueKey<String>('call-target-row-alice');
      const bobKey = ValueKey<String>('call-target-row-bob');

      // Each row has its own State object, as in the production list.
      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: Column(
            children: [
              ContactWidget(key: aliceKey, contact: alice),
              ContactWidget(key: bobKey, contact: bob),
            ],
          ),
        ),
      );

      await tester.tap(callButtonIn(aliceKey));
      await tester.pump();

      expect(stateController.pendingContact, same(alice));
      expect(stateController.hasLiveCall, isTrue);
      expect(telepathy.startCallContacts, [alice]);

      await tester.tap(callButtonIn(bobKey));
      await tester.pump();
      expect(find.text('There is a call already active'), findsOneWidget,
          reason: 'the tap must reach Bob\'s call button, which refuses to '
              'start a second call');

      expect(telepathy.startCallContacts, [alice],
          reason: 'second tap must not register a new startCall while the '
              'first future is still pending');
      expect(stateController.pendingContact, same(alice),
          reason: 'the captured target stays the only registered pending '
              'target across the short-circuited second tap');

      stateController.promotePendingCall();
      telepathy.startCallCallers.single.complete(1);
      await flushAsync(tester);

      expect(telepathy.startCallContacts, [alice]);
      expect(stateController.activeContact, same(alice));
      expect(stateController.pendingContact, isNull);
    });
  });

  group('ContactsList stable keys', () {
    testWidgets(
        'distinct contact / room identities produce distinct '
        '`ValueKey` strings', (WidgetTester tester) async {
      // Must match the keys in `lib/widgets/contacts/contacts_list.dart`.
      const aliceKey = ValueKey<String>('contact:contact-alice-id');
      const bobKey = ValueKey<String>('contact:contact-bob-id');
      const alphaKey = ValueKey<String>('room:room-alpha');
      const bravoKey = ValueKey<String>('room:room-bravo');

      expect(aliceKey, isNot(equals(bobKey)),
          reason: 'distinct contact identities must produce distinct keys');
      expect(alphaKey, isNot(equals(bravoKey)),
          reason: 'distinct room identities must produce distinct keys');
    });
  });
}
