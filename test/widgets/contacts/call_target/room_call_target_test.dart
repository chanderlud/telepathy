import 'dart:async';

import 'package:flutter/foundation.dart';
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
import 'package:telepathy/models/index.dart';
import 'package:telepathy/widgets/contacts/room_widget.dart';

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

  group('RoomWidget call-target capture across rebuilds', () {
    late FakeSoundHandle handle;
    late FakeSoundPlayer player;
    late RecordingTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late Room alpha;
    late Room bravo;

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
      bravo = Room(
        id: 'room-bravo',
        peerIds: const ['peer-3', 'peer-4'],
        nickname: 'Bravo Room',
      );
    });

    testWidgets(
        'a locked output device does not stop a room call from reaching '
        'joinRoom', (WidgetTester tester) async {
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
          child: RoomWidget(room: alpha),
        ),
      );

      await tester.tap(callButton);
      await tester.pump();

      expect(stateController.pendingRoom, same(alpha),
          reason:
              'the selected room must become pending before playback fails');
      expect(telepathy.joinRoomMemberStrings, [alpha.peerIds],
          reason: 'backend request must start before optional sound playback');
      telepathy.joinRoomCallers.single.complete(1);
      await flushAsync(tester);
      expect(throwingPlayer.playCalls, 1,
          reason: 'best-effort outgoing sound must attempt playback after '
              'the backend accepts the room request');
      expect(telepathy.joinRoomMemberStrings, [alpha.peerIds],
          reason: 'best-effort outgoing sound must not block joinRoom when '
              'SoundPlayer.play throws DartError');
    });

    testWidgets('joining a room waits for the microphone',
        (WidgetTester tester) async {
      stubOutgoingRingtone(tester);
      final systemDialog = Completer<PermissionStatus>();
      microphone.answer = systemDialog.future;

      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(room: alpha),
        ),
      );
      expect(microphone.requests, 0);

      await tester.tap(callButton);
      await tester.pump();
      expect(microphone.requests, 1);
      expect(telepathy.joinRoomMemberStrings, isEmpty);

      systemDialog.complete(PermissionStatus.granted);
      await flushAsync(tester);
      expect(microphone.notificationRequests,
          defaultTargetPlatform == TargetPlatform.android ? 1 : 0);
      expect(telepathy.joinRoomMemberStrings, [alpha.peerIds]);
      telepathy.joinRoomCallers.single.complete(1);
      await flushAsync(tester);
    }, variant: askingPlatforms);

    testWidgets('an empty room can be cancelled before any peer connects',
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

      await tester.tap(callButton);
      await tester.pump();

      expect(stateController.status, 'Connecting');
      expect(stateController.pendingRoom, same(alpha));
      expect(alpha.online, isEmpty);
      expect(find.bySemanticsLabel('End call icon'), findsOneWidget);
      expect(find.bySemanticsLabel('Call icon'), findsNothing);

      await tester.tap(find.bySemanticsLabel('End call icon'));
      await tester.pump();

      expect(telepathy.endCallCalls, 1);
      expect(telepathy.startOperations.single.cancelled, isTrue,
          reason: 'hangup must cancel the exact deferred room operation');
      expect(stateController.callLifecycle, CallLifecycle.ending);
      expect(stateController.pendingRoom, same(alpha),
          reason: 'the frontend attempt remains until its request settles');

      telepathy.joinRoomCallers.single.complete();
      await flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(stateController.pendingRoom, isNull,
          reason: 'settled cancelled join must clean up its frontend slot');
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets(
        'cancelling a deferred room join waits for backend hangup before teardown',
        (WidgetTester tester) async {
      stubOutgoingRingtone(tester);
      final endCallCompleter = Completer<void>();
      telepathy.endCallCompleter = endCallCompleter;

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

      final operation = telepathy.startOperations.single;
      await tester.tap(
        find.bySemanticsLabel('End call icon'),
        warnIfMissed: false,
      );
      await tester.pump();

      expect(operation.cancelled, isTrue,
          reason: 'hangup must cancel the operation created for this join');
      expect(telepathy.endCallCalls, 1,
          reason: 'cancelling one room join must request one backend hangup');
      expect(stateController.callLifecycle, CallLifecycle.ending,
          reason:
              'lifecycle must remain ending while backend hangup is pending');
      expect(stateController.pendingRoom, same(alpha),
          reason: 'deferred join target must survive until backend teardown');

      endCallCompleter.complete();
      await flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.ending,
          reason: 'deferred join still owns lifecycle cleanup after hangup');
      expect(stateController.pendingRoom, same(alpha),
          reason: 'deferred join target must remain pending until it settles');

      telepathy.joinRoomCallers.single.complete(1);
      await flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(stateController.pendingRoom, isNull,
          reason: 'settled cancelled join must release its pending room');
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets(
        'a synchronous room setup error resets state and shows one dialog',
        (WidgetTester tester) async {
      stubOutgoingRingtone(tester);
      var stateResets = 0;
      var previousLifecycle = stateController.callLifecycle;
      stateController.addListener(() {
        if (previousLifecycle != CallLifecycle.idle &&
            stateController.callLifecycle == CallLifecycle.idle) {
          stateResets += 1;
        }
        previousLifecycle = stateController.callLifecycle;
      });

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
      telepathy.joinRoomCallers.single.completeError(
        const DartError(message: 'selected input device is unavailable'),
      );
      await tester.pumpAndSettle();

      expect(stateResets, 1,
          reason: 'returned setup error must be the only reset path');
      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(find.text('Call failed'), findsOneWidget);
      expect(find.text('selected input device is unavailable'), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets(
        'a mid-flight target swap does not redirect the captured '
        'joinRoom continuation onto the new room', (WidgetTester tester) async {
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

      expect(stateController.pendingRoom, same(alpha),
          reason: 'pending slot must be the captured room the user clicked');
      expect(
          telepathy.joinRoomMemberStrings,
          [
            <String>['peer-1', 'peer-2'],
          ],
          reason: 'captured room\'s peer ids must be used for joinRoom');

      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(
            key: const ValueKey<String>('call-target-room-row'),
            room: bravo,
          ),
        ),
      );
      await tester.pump();

      stateController.promotePendingCall();
      telepathy.joinRoomCallers.single.complete(1);
      await flushAsync(tester);

      expect(
          telepathy.joinRoomMemberStrings,
          [
            <String>['peer-1', 'peer-2'],
          ],
          reason: 'joinRoom must use the captured target\'s peer ids, not the '
              'fresh widget.room');
      expect(stateController.activeRoom, same(alpha),
          reason: 'only the captured target should be promoted to active; the '
              'swap target must not be promoted by another widget\'s '
              'continuation');
      expect(stateController.pendingRoom, isNull,
          reason: 'promotion must clear the pending slot');
      expect(alpha.online, isEmpty,
          reason: 'captured target\'s online list is cleared on success');
    });

    testWidgets(
        'a mid-flight second tap on the swap target still observes the '
        'first target as the only one promoted', (WidgetTester tester) async {
      stubOutgoingRingtone(tester);

      const alphaKey = ValueKey<String>('call-target-room-alpha');
      const bravoKey = ValueKey<String>('call-target-room-bravo');

      await tester.pumpWidget(
        callTargetHarness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: Column(
            children: [
              RoomWidget(key: alphaKey, room: alpha),
              RoomWidget(key: bravoKey, room: bravo),
            ],
          ),
        ),
      );

      await tester.tap(callButtonIn(alphaKey));
      await tester.pump();

      expect(stateController.pendingRoom, same(alpha));
      expect(stateController.hasLiveCall, isTrue);
      expect(telepathy.joinRoomMemberStrings, [
        <String>['peer-1', 'peer-2'],
      ]);

      await tester.tap(callButtonIn(bravoKey));
      await tester.pump();
      expect(find.text('There is a call already active'), findsOneWidget,
          reason: 'the tap must reach Bravo\'s call button, which refuses to '
              'start a second call');

      expect(
          telepathy.joinRoomMemberStrings,
          [
            <String>['peer-1', 'peer-2'],
          ],
          reason: 'second tap must not register a new joinRoom while the first '
              'future is still pending');
      expect(stateController.pendingRoom, same(alpha),
          reason: 'the captured target stays the only registered pending '
              'target across the short-circuited second tap');

      stateController.promotePendingCall();
      telepathy.joinRoomCallers.single.complete(1);
      await flushAsync(tester);

      expect(stateController.activeRoom, same(alpha));
      expect(stateController.pendingRoom, isNull);
    });
  });
}
