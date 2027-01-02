import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/screens/settings/sections/profiles.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../support/control_finders.dart';
import 'support/profiles_page.dart';

void main() {
  setUp(() {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets('a long profile name leaves the buttons of its row in reach',
      (WidgetTester tester) async {
    const String name = 'Æthelred the Unready of Wessex · 二台目のノートパソコン · '
        'spare key for the office laptop on the third floor';
    final profilesController = FakeProfilesController()
      ..addProfile('Beta')
      ..addProfile(name);

    await tester.pumpProfileSettings(profilesController: profilesController);

    final Rect page = tester.getRect(find.byType(ProfileSettings));
    expect(
        tester.getRect(find.text(name)).left, greaterThanOrEqualTo(page.left));
    expect(tester.getRect(deleteButtonFor(name)).right,
        lessThanOrEqualTo(page.right));

    await tester.tap(buttonOf(find.text('Set Active')));
    await tester.pumpAndSettle();
    expect(profilesController.switchActiveCalls, <String>['profile-1']);
  });

  testWidgets('Set Active stays blocked while audio changes are blocked',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()..addProfile('Alpha');
    profilesController.addProfile('Beta');
    final stateController = StateController();

    await tester.pumpProfileSettings(
      profilesController: profilesController,
      stateController: stateController,
    );

    stateController.setPendingRoom(_roomFixture('connecting'));
    await tester.pump();

    final setActive = buttonOf(find.text('Set Active'));
    expect(tester.getSemantics(setActive), isEnabledControl(false));

    await tester.tap(setActive);
    await tester.pump();

    expect(profilesController.switchActiveCalls, isEmpty);
  });

  testWidgets(
      'active profile deletion stays blocked while audio changes are blocked',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()..addProfile('Alpha');
    profilesController.addProfile('Beta');
    final stateController = StateController();
    stateController.setInAudioTest(true);

    await tester.pumpProfileSettings(
      profilesController: profilesController,
      stateController: stateController,
    );

    expect(
        tester.getSemantics(deleteButtonFor('Alpha')), isEnabledControl(false),
        reason: 'the active profile cannot be deleted during an audio test');
    expect(
        tester.getSemantics(deleteButtonFor('Beta')), isEnabledControl(true));
  });

  testWidgets('pending operation disables profile mutation controls',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()..addProfile('Alpha');
    profilesController.addProfile('Beta');

    await tester.pumpProfileSettings(profilesController: profilesController);

    profilesController.setPending(true);
    await tester.pump();

    expect(tester.getSemantics(buttonOf(find.text('Set Active'))),
        isEnabledControl(false));
    expect(
        tester.getSemantics(deleteButtonFor('Alpha')), isEnabledControl(false));
    expect(
        tester.getSemantics(deleteButtonFor('Beta')), isEnabledControl(false));
    expect(tester.getSemantics(createProfileButton), isEnabledControl(false));

    await tester.tap(createProfileButton, warnIfMissed: false);
    await tester.tap(deleteButtonFor('Beta'), warnIfMissed: false);
    await tester.pumpAndSettle();
    expect(find.text('Create Profile'), findsNothing,
        reason: 'a disabled control must not open its dialog');
    expect(find.text('Delete Profile'), findsNothing);
  });

  testWidgets('Set Active calls only switchActiveProfile',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()..addProfile('Alpha');
    profilesController.addProfile('Beta');

    await tester.pumpProfileSettings(profilesController: profilesController);

    await tester.tap(buttonOf(find.text('Set Active')));
    await tester.pumpAndSettle();

    expect(profilesController.switchActiveCalls, <String>['profile-1']);
    expect(profilesController.removeCalls, isEmpty);
  });

  testWidgets('uncommitted deletion failure remains an ordinary dialog error',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()
      ..addProfile('Alpha')
      ..removeError = StateError('index write failed');

    await tester.pumpProfileSettings(profilesController: profilesController);

    await tester.tap(deleteButtonFor('Alpha'));
    await tester.pumpAndSettle();
    await tester.tap(buttonOf(find.text('Delete')));
    await tester.pumpAndSettle();

    expect(profilesController.removeCalls, <String>['profile-0']);
    expect(
      find.text('Could not delete profile. Please try again.'),
      findsOneWidget,
    );
    expect(find.text('Retry Cleanup'), findsNothing);
    expect(find.text('Retry'), findsNothing);
    expect(find.textContaining('Details:'), findsNothing);
  });

  testWidgets(
      'committed deletion cleanup failure closes dialog with startup retry notice',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()
      ..addProfile('Alpha')
      ..removeCommitsBeforeFailure = true
      ..removeError = StateError('secure storage unavailable');

    await tester.pumpProfileSettings(profilesController: profilesController);

    await tester.tap(deleteButtonFor('Alpha'));
    await tester.pumpAndSettle();
    await tester.tap(buttonOf(find.text('Delete')));
    await tester.pumpAndSettle();

    expect(profilesController.removeCalls, <String>['profile-0']);
    expect(find.text('Delete Profile'), findsNothing);
    expect(
      find.text('Profile deleted. Cleanup will retry at next startup.'),
      findsOneWidget,
    );
    expect(find.text('Retry Cleanup'), findsNothing);

    // The notice stays up for 4 s.
    await tester.pump(const Duration(milliseconds: 3500));
    expect(
      find.text('Profile deleted. Cleanup will retry at next startup.'),
      findsOneWidget,
    );
    await tester.pump(const Duration(milliseconds: 600));
    await tester.pumpAndSettle();
    expect(
      find.text('Profile deleted. Cleanup will retry at next startup.'),
      findsNothing,
    );
  });

  testWidgets('Cancel closes the delete dialog without deleting',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()
      ..addProfile('Ada Lovelace')
      ..addProfile('Grace Hopper');

    await tester.pumpProfileSettings(profilesController: profilesController);

    await tester.tap(deleteButtonFor('Grace Hopper'));
    await tester.pumpAndSettle();
    expect(find.text('Are you sure you want to delete this profile?'),
        findsOneWidget);

    await tester.tap(buttonOf(find.text('Cancel')));
    await tester.pumpAndSettle();

    expect(find.text('Are you sure you want to delete this profile?'),
        findsNothing);
    expect(profilesController.removeCalls, isEmpty);
    expect(find.text('Grace Hopper'), findsOneWidget);
  });

  testWidgets('neighbouring rows differ, and the last one is always raised',
      (WidgetTester tester) async {
    final TpColors colors = TpThemeData.dark().colors;
    for (final int count in <int>[3, 4]) {
      final profilesController = FakeProfilesController();
      for (int i = 1; i <= count; i++) {
        profilesController.addProfile('Profile $i');
      }
      await tester.pumpProfileSettings(profilesController: profilesController);
      final List<Color?> rows = <Color?>[
        for (final Profile profile in profilesController.profiles.values)
          (tester
                  .widgetList<Container>(find.ancestor(
                      of: find.text(profile.nickname),
                      matching: find.byType(Container)))
                  .first
                  .decoration! as BoxDecoration)
              .color,
      ];
      for (int i = 1; i < rows.length; i++) {
        expect(rows[i], isNot(rows[i - 1]), reason: 'row $i of $count');
      }
      expect(rows.toSet(), <Color>{colors.transparent, colors.bgRaised});
      expect(rows.last, colors.bgRaised, reason: '$count rows');
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('Copy Peer ID waits for the inactive profile ID to be written',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()
      ..addProfile('Ada Lovelace')
      ..addProfile('Grace Hopper');
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        const MethodChannel('telepathy/clipboard'), (call) async => false);
    final Completer<void> write = Completer<void>();
    final List<Object?> clipboard = <Object?>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (MethodCall call) async {
        if (call.method == 'Clipboard.setData') {
          clipboard.add((call.arguments as Map<Object?, Object?>)['text']);
          await write.future;
        }
        return null;
      },
    );
    addTearDown(() => tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform, null));

    await tester.pumpProfileSettings(profilesController: profilesController);

    final Finder copyGrace = buttonOf(find.descendant(
      of: find
          .ancestor(of: find.text('Grace Hopper'), matching: find.byType(Row))
          .first,
      matching: find.bySemanticsLabel('Copy Peer ID'),
    ));
    expect(tester.getSemantics(copyGrace),
        isSemantics(tooltip: 'Copy Peer ID', isButton: true));
    await tester.tap(copyGrace);
    await tester.pump();

    expect(clipboard, <Object?>['peer-profile-1']);
    expect(find.text('Peer ID copied'), findsNothing);
    write.complete();
    await tester.pumpAndSettle();
    expect(find.text('Peer ID copied'), findsOneWidget);
    expect(find.bySemanticsLabel('Peer ID copied'), findsOneWidget);
    await tester.pump(TpToast.defaultDuration);
    await tester.pumpAndSettle();
    expect(find.text('Peer ID copied'), findsNothing);
  },
      variant: const TargetPlatformVariant(<TargetPlatform>{
        TargetPlatform.iOS,
        TargetPlatform.android,
        TargetPlatform.linux,
      }));

  testWidgets('Copy Peer ID reports an unavailable clipboard', (tester) async {
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (MethodCall call) async {
        if (call.method == 'Clipboard.setData') throw MissingPluginException();
        return null;
      },
    );
    await tester.pumpProfileSettings(
      profilesController: FakeProfilesController()..addProfile('Grace Hopper'),
    );

    await tester.tap(buttonOf(find.bySemanticsLabel('Copy Peer ID')));
    await tester.pumpAndSettle();

    expect(find.text('Could not copy peer ID'), findsOneWidget);
    expect(find.text('Peer ID copied'), findsNothing);
  });

  // The user can dismiss the confirmation or open something else before storage
  // answers.
  testWidgets('a save that fails after the page closed says nothing',
      (WidgetTester tester) async {
    final Completer<void> disk = Completer<void>();
    final profilesController = FakeProfilesController()
      ..addProfile('Alpha')
      ..createError = StateError('the keyring is locked')
      ..creating = disk.future;
    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');
    await tester.tap(buttonOf(find.text('Create')));
    await tester.pump();

    await tester.pumpWidget(const SizedBox());
    disk.complete();
    await tester.pump();

    expect(tester.takeException(), isNull);
  });
}

Room _roomFixture(String id) => Room(
      id: id,
      peerIds: <String>[],
      nickname: 'Room $id',
    );
