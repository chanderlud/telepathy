import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/room_widget.dart';

import '../../../support/control_finders.dart';
import '../../../support/fake_contact.dart';
import '../../../support/platform/microphone_permission.dart';
import 'support/call_target_harness.dart';
import 'support/pending_identity_switch.dart';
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

  test('prepared profile switch settles after opaque lease completion',
      () async {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    final telepathy = RecordingTelepathy();
    final fixture = await seedPendingIdentitySwitch(telepathy: telepathy);

    expect(fixture.profilesController.isIdentitySwitchPending, isTrue);
    await commitIdentitySwitch(fixture, telepathy);
  });

  group('ContactWidget edit dialog lifecycle-locks pending targets', () {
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

    testWidgets('a pending contact cannot be deleted from the edit dialog',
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

      final StartOperation operation = telepathy.newStartOperation();
      stateController.setPendingContact(alice, operation);
      await tester.pump();

      expect(stateController.pendingContact, same(alice),
          reason: 'fixture precondition: alice must be the pending target');

      // Tapping the row body (not a button) opens the edit dialog.
      await tester.tap(find.text('Alice Ng'));
      await tester.pumpAndSettle();

      await tester.tap(find.bySemanticsLabel('Delete contact icon'));
      await tester.pumpAndSettle();

      expect(
        find.text('Cannot delete a contact while a call is being placed'),
        findsOneWidget,
        reason: 'pending target delete must be rejected with a dedicated '
            'message that distinguishes it from the active-call case',
      );
      expect(stateController.pendingContact, same(alice),
          reason: 'rejected delete must not tear down the pending slot');
    });

    testWidgets('a pending contact nickname field is disabled',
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

      final StartOperation operation = telepathy.newStartOperation();
      stateController.setPendingContact(alice, operation);
      await tester.pump();

      await tester.tap(find.text('Alice Ng'));
      await tester.pumpAndSettle();

      expect(tester.getSemantics(find.byType(EditableText)),
          isEnabledControl(false),
          reason: 'pending target must not allow identity-changing edits '
              'while the backend start request is in flight');
    });
  });

  group('RoomWidget edit dialog lifecycle-locks pending targets', () {
    late FakeSoundHandle handle;
    late FakeSoundPlayer player;
    late RecordingTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late Room alpha;

    setUp(() async {
      FlutterSecureStorage.setMockInitialValues(<String, String>{});
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      handle = FakeSoundHandle();
      player = FakeSoundPlayer(handle);
      telepathy = RecordingTelepathy();
      stateController = StateController();
      profilesController = await seededProfilesController();
      alpha = Room(
        id: 'room-alpha',
        peerIds: const ['peer-1', 'peer-2'],
        nickname: 'Alpha Room',
      );
    });

    testWidgets('a pending room cannot be deleted from the edit dialog',
        (WidgetTester tester) async {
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

      final StartOperation operation = telepathy.newStartOperation();
      stateController.setPendingRoom(alpha, operation);
      await tester.pump();

      expect(stateController.pendingRoom, same(alpha),
          reason: 'fixture precondition: alpha must be the pending target');

      await tester.tap(find.text('Alpha Room'));
      await tester.pumpAndSettle();

      await tester.tap(find.bySemanticsLabel('Delete room icon'));
      await tester.pumpAndSettle();

      expect(
        find.text('Cannot delete a room while a call is being placed'),
        findsOneWidget,
        reason: 'pending target delete must be rejected with a dedicated '
            'message that distinguishes it from the active-call case',
      );
      expect(stateController.pendingRoom, same(alpha),
          reason: 'rejected delete must not tear down the pending slot');
    });

    testWidgets('a pending room nickname cannot be saved from the edit dialog',
        (WidgetTester tester) async {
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

      final StartOperation operation = telepathy.newStartOperation();
      stateController.setPendingRoom(alpha, operation);
      await tester.pump();

      await tester.tap(find.text('Alpha Room'));
      await tester.pumpAndSettle();

      // Save is gated too, because a stale controller value could otherwise
      // rename the room.
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();

      expect(
        find.text('Cannot rename a room while a call is being placed'),
        findsOneWidget,
        reason: 'pending target rename must be rejected with a dedicated '
            'message that distinguishes it from the active-call case',
      );
      expect(alpha.nickname, 'Alpha Room',
          reason: 'rejected rename must leave the room identity intact');

      expect(tester.getSemantics(find.byType(EditableText)),
          isEnabledControl(false),
          reason: 'pending target must not allow identity-changing edits');
    });
  });
}
