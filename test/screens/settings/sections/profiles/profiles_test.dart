import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/calls/accept_call_prompt.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/screens/settings/sections/profiles.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../support/control_finders.dart';
import '../../../../support/fake_contact.dart';
import '../../../../support/test_page.dart';

void main() {
  setUp(() {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets('pressing Enter in create dialog creates a profile',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Keyboard Profile');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();

    expect(find.text('Create Profile'), findsNothing);
    expect(find.text('Keyboard Profile'), findsOneWidget);
    expect(profilesController.createdNames, <String>['Keyboard Profile']);
  });

  testWidgets('Create button rejects empty profile names',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.tap(buttonOf(find.text('Create')));
    await tester.pumpAndSettle();

    expect(find.text('Profile name is required.'), findsOneWidget);
    expect(profilesController.createdNames, isEmpty);

    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');
    await tester.pump();
    expect(find.text('Profile name is required.'), findsNothing,
        reason: 'typing a name clears the error');
    await tester.tap(buttonOf(find.text('Create')));
    await tester.pumpAndSettle();
    expect(profilesController.createdNames, <String>['Zoë’s Laptop']);
  });

  testWidgets('create dialog rejects duplicate profile names',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()..addProfile('Existing');

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'existing');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();

    expect(
      find.text('A profile named "existing" already exists.'),
      findsOneWidget,
    );
    expect(profilesController.createdNames, isEmpty);
  });

  testWidgets('a name that differs in case or outer spaces is a duplicate',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()
      ..addProfile(' Existing ');

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), '  EXISTING ');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();

    expect(
      find.text('A profile named "EXISTING" already exists.'),
      findsOneWidget,
    );

    await tester.enterText(find.byType(EditableText), '   ');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(find.text('Profile name is required.'), findsOneWidget);
    expect(profilesController.createdNames, isEmpty);
  });

  testWidgets('a profile that cannot be saved is reported',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()
      ..addProfile('Alpha')
      ..createError = StateError('the keyring is locked');

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');
    await tester.tap(buttonOf(find.text('Create')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 500));

    expect(find.text('Could not create profile. Please try again.'),
        findsOneWidget);
    expect(find.text('Zoë’s Laptop'), findsNothing);
    expect(profilesController.profiles, hasLength(1));

    await tester.pump(const Duration(seconds: 5));
    await tester.pumpAndSettle();
    expect(
        find.text('Could not create profile. Please try again.'), findsNothing);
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
    expect(tester.getRect(_deleteButtonFor(name)).right,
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
        tester.getSemantics(_deleteButtonFor('Alpha')), isEnabledControl(false),
        reason: 'the active profile cannot be deleted during an audio test');
    expect(
        tester.getSemantics(_deleteButtonFor('Beta')), isEnabledControl(true));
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
    expect(tester.getSemantics(_deleteButtonFor('Alpha')),
        isEnabledControl(false));
    expect(
        tester.getSemantics(_deleteButtonFor('Beta')), isEnabledControl(false));
    expect(tester.getSemantics(_createProfileButton), isEnabledControl(false));

    await tester.tap(_createProfileButton, warnIfMissed: false);
    await tester.tap(_deleteButtonFor('Beta'), warnIfMissed: false);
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

    await tester.tap(_deleteButtonFor('Alpha'));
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

    await tester.tap(_deleteButtonFor('Alpha'));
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

    await tester.tap(_deleteButtonFor('Grace Hopper'));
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

  testWidgets('Escape dismisses the create dialog without creating a profile',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();

    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    expect(find.text('Create Profile'), findsNothing);
    expect(profilesController.createdNames, isEmpty);
  });

  testWidgets('the create dialog still works after its page closed',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();
    final Route<void> page =
        await tester.pushProfileSettingsPage(profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');

    page.navigator!.removeRoute(page);
    await tester.pumpAndSettle();
    await tester.tap(buttonOf(find.text('Create')));
    await tester.pumpAndSettle();

    expect(profilesController.createdNames, <String>['Zoë’s Laptop']);
    expect(find.text('Create Profile'), findsNothing);
  });

  testWidgets('a second Enter while the create dialog closes does nothing',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();
    await tester.pushProfileSettingsPage(profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pump(const Duration(milliseconds: 20));
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();

    expect(profilesController.createdNames, <String>['Zoë’s Laptop']);
    expect(find.byType(ProfileSettings), findsOneWidget,
        reason: 'the page below the dialog stays open');
  });

  testWidgets('the create dialog opens empty after one that was dismissed',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController();
    await tester.pumpProfileSettings(profilesController: profilesController);
    await tester.openCreateProfileDialog();
    await tester.enterText(find.byType(EditableText), 'Zoë’s Laptop');
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    await tester.openCreateProfileDialog();

    expect(
        tester.widget<EditableText>(find.byType(EditableText)).controller.text,
        isEmpty);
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

  testWidgets('Copy Peer ID copies the row profile peer ID',
      (WidgetTester tester) async {
    final profilesController = FakeProfilesController()
      ..addProfile('Ada Lovelace')
      ..addProfile('Grace Hopper');
    final List<Object?> clipboard = <Object?>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (MethodCall call) async {
        if (call.method == 'Clipboard.setData') {
          clipboard.add((call.arguments as Map<Object?, Object?>)['text']);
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

  group('deleting a profile while storage is slow', () {
    late _SlowSecureStorage keyring;
    late _SlowPreferences options;
    late _CountingProfilesController profilesController;

    // Not in setUp, because futures made outside the test body do not run on
    // the fake clock the test pumps.
    Future<Route<void>> openSettings(WidgetTester tester) async {
      keyring = _SlowSecureStorage();
      options = _SlowPreferences();
      profilesController =
          await _savedProfiles(storage: keyring, options: options);
      return tester.pushProfileSettingsPage(profilesController);
    }

    testWidgets(
        'a delete that finishes after its confirmation was dismissed leaves '
        'the Settings page open', (WidgetTester tester) async {
      final Route<void> settings = await openSettings(tester);
      keyring.deletes.hold();

      await tester.pressDeleteFor('Work Laptop');
      expect(keyring.deletes.hasWaiting, isTrue,
          reason: 'the delete is still waiting for the keyring');

      await tester.tap(buttonOf(find.text('Cancel')));
      await tester.pumpAndSettle();
      expect(find.text('Delete Profile'), findsNothing);

      keyring.deletes.release();
      await tester.pumpAndSettle();

      expect(settings.isCurrent, isTrue,
          reason: 'the finished delete must not close the Settings page');
      expect(find.byType(ProfileSettings), findsOneWidget);
      expect(find.text('Work Laptop'), findsNothing,
          reason: 'the profile was deleted');
      expect(find.text('Ada Lovelace'), findsOneWidget);
      expect(find.text('Zoë’s Desktop'), findsOneWidget);
    });

    testWidgets(
        'a delete that finishes after its confirmation was dismissed does '
        'not close a confirmation opened in the meantime',
        (WidgetTester tester) async {
      final Route<void> settings = await openSettings(tester);
      keyring.deletes.hold();

      await tester.pressDeleteFor('Work Laptop');
      // A click outside the dialog dismisses it while the keyring is busy.
      await tester.tapAt(const Offset(4, 4));
      await tester.pumpAndSettle();
      expect(find.text('Delete Profile'), findsNothing);

      await tester.tap(_deleteButtonFor('Zoë’s Desktop'));
      await tester.pumpAndSettle();
      expect(find.text('Delete Profile'), findsOneWidget);

      keyring.deletes.release();
      await tester.pumpAndSettle();

      expect(find.text('Delete Profile'), findsOneWidget,
          reason: 'the open confirmation is for another profile');
      expect(find.text('Work Laptop'), findsNothing);
      expect(find.text('Zoë’s Desktop'), findsOneWidget);

      await tester.tap(buttonOf(find.text('Delete')));
      await tester.pumpAndSettle();

      expect(find.text('Delete Profile'), findsNothing);
      expect(find.text('Zoë’s Desktop'), findsNothing);
      expect(settings.isCurrent, isTrue);
    });

    testWidgets(
        'a delete that fails after its confirmation was dismissed leaves the '
        'closed dialog and the Settings page alone',
        (WidgetTester tester) async {
      final Route<void> settings = await openSettings(tester);
      options.indexWrites.hold();

      await tester.pressDeleteFor('Work Laptop');
      expect(options.indexWrites.hasWaiting, isTrue,
          reason: 'the delete is still waiting for the profile index');

      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(find.text('Delete Profile'), findsNothing);

      options.indexWrites.failWith(StateError('profile index write failed'));
      options.indexWrites.release();
      await tester.pumpAndSettle();

      expect(settings.isCurrent, isTrue);
      expect(find.text('Work Laptop'), findsOneWidget,
          reason: 'nothing was deleted');
      expect(profilesController.profiles, contains('work-laptop'));
      expect(find.text('Could not delete profile. Please try again.'),
          findsNothing);
    });

    testWidgets(
        'a dismissed delete whose cleanup fails still announces it and '
        'leaves the Settings page open', (WidgetTester tester) async {
      final Route<void> settings = await openSettings(tester);
      keyring.deletes.hold();

      await tester.pressDeleteFor('Work Laptop');
      await tester.tap(buttonOf(find.text('Cancel')));
      await tester.pumpAndSettle();

      keyring.deletes.failWith(StateError('keyring is locked'));
      keyring.deletes.release();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 300));

      expect(
        find.text('Profile deleted. Cleanup will retry at next startup.'),
        findsOneWidget,
      );
      expect(settings.isCurrent, isTrue,
          reason: 'the finished delete must not close the Settings page');
      expect(find.text('Work Laptop'), findsNothing);

      // Let the 4 s notice run out.
      await tester.pump(const Duration(seconds: 4));
      await tester.pumpAndSettle();
    });

    testWidgets('a cleanup that fails after the page closed says nothing',
        (WidgetTester tester) async {
      await openSettings(tester);
      keyring.deletes.hold();
      await tester.pressDeleteFor('Work Laptop');

      await tester.pumpWidget(const SizedBox());
      keyring.deletes.failWith(StateError('keyring is locked'));
      keyring.deletes.release();
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(profilesController.profiles.values.map((p) => p.nickname),
          isNot(contains('Work Laptop')));
    });

    testWidgets(
        'pressing Delete again while the delete is in flight does nothing '
        'more', (WidgetTester tester) async {
      final Route<void> settings = await openSettings(tester);
      keyring.deletes.hold();

      await tester.tap(_deleteButtonFor('Work Laptop'));
      await tester.pumpAndSettle();
      final Finder delete = buttonOf(find.text('Delete'));
      // A double click lands both presses before the next frame.
      await tester.tap(delete);
      await tester.tap(delete);
      await tester.pump();

      expect(tester.getSemantics(delete), isEnabledControl(false),
          reason: 'Delete is unavailable while its delete is in flight');
      expect(tester.getSemantics(buttonOf(find.text('Cancel'))),
          isEnabledControl(true));
      await tester.tap(delete, warnIfMissed: false);
      await tester.pump();
      expect(profilesController.deleteRequests, 1,
          reason: 'the extra presses must not start another delete');

      keyring.deletes.release();
      await tester.pumpAndSettle();

      expect(find.text('Delete Profile'), findsNothing);
      expect(settings.isCurrent, isTrue,
          reason: 'one delete closes one route: its confirmation');
      expect(find.text('Work Laptop'), findsNothing);
    });

    testWidgets(
        'a finished delete closes its confirmation underneath an incoming '
        'call prompt and leaves the prompt open', (WidgetTester tester) async {
      final Route<void> settings = await openSettings(tester);
      keyring.deletes.hold();

      await tester.pressDeleteFor('Work Laptop');

      // A call comes in while the keyring is still busy. The app opens the
      // prompt on the root navigator, above whatever is showing.
      final Future<bool> answer = acceptCallPrompt(
        settings.navigator!.context,
        FakeContact(id: 'peer-grace-hopper', contactNickname: 'Grace Hopper'),
        Completer<void>().future,
      );
      await tester.pumpAndSettle();
      expect(find.text('Accept call from Grace Hopper?'), findsOneWidget);

      keyring.deletes.release();
      await tester.pumpAndSettle();

      expect(find.text('Accept call from Grace Hopper?'), findsOneWidget,
          reason: 'the finished delete must not answer the call');
      expect(find.text('Delete Profile'), findsNothing,
          reason: 'the confirmation closes underneath the prompt');

      await tester.tap(buttonOf(find.text('Accept')));
      await tester.pumpAndSettle();
      expect(await answer, isTrue);
      expect(settings.isCurrent, isTrue);
      expect(find.text('Work Laptop'), findsNothing);

      // Run out the prompt's 10 s answer timeout.
      await tester.pump(const Duration(seconds: 10));
    });

    testWidgets(
        'a failed delete keeps its confirmation open with the error and can '
        'be retried', (WidgetTester tester) async {
      final Route<void> settings = await openSettings(tester);
      options.indexWrites.failWith(StateError('profile index write failed'));

      await tester.pressDeleteFor('Work Laptop');
      await tester.pumpAndSettle();

      expect(find.text('Delete Profile'), findsOneWidget);
      expect(find.text('Could not delete profile. Please try again.'),
          findsOneWidget);
      expect(find.text('Work Laptop'), findsOneWidget);
      expect(tester.getSemantics(buttonOf(find.text('Delete'))),
          isEnabledControl(true),
          reason: 'Delete is available again for another try');

      options.indexWrites.failWith(null);
      await tester.tap(buttonOf(find.text('Delete')));
      await tester.pumpAndSettle();

      expect(find.text('Delete Profile'), findsNothing);
      expect(find.text('Work Laptop'), findsNothing);
      expect(profilesController.profiles, isNot(contains('work-laptop')));
      expect(profilesController.deleteRequests, 2);
      expect(settings.isCurrent, isTrue);
    });
  });
}

/// The delete button in the list row of the profile named [name].
Finder _deleteButtonFor(String name) => buttonOf(find.descendant(
      of: find.ancestor(of: find.text(name), matching: find.byType(Row)).first,
      matching: find.bySemanticsLabel('Delete Profile'),
    ));

final Finder _createProfileButton =
    buttonOf(find.bySemanticsLabel('Create Profile'));

Room _roomFixture(String id) => Room(
      id: id,
      peerIds: <String>[],
      nickname: 'Room $id',
    );

/// The real profiles controller with three saved profiles, the first one
/// active, stored the way the controller persists them.
Future<_CountingProfilesController> _savedProfiles({
  required FlutterSecureStorage storage,
  required SharedPreferencesAsync options,
}) async {
  const List<(String, String, int)> saved = <(String, String, int)>[
    ('ada-main', 'Ada Lovelace', 1),
    ('work-laptop', 'Work Laptop', 2),
    ('zoe-desktop', 'Zoë’s Desktop', 3),
  ];
  for (final (String id, String nickname, int keyByte) in saved) {
    await storage.write(
      key: '$id-keypair',
      value: base64Encode(List<int>.filled(32, keyByte)),
    );
    await storage.write(key: '$id-peerId', value: 'peer-$id');
    await storage.write(key: '$id-nickname', value: nickname);
    await storage.write(key: '$id-contacts', value: '{}');
    await storage.write(key: '$id-rooms', value: '{}');
  }
  await options.setStringList(
    'profilesV2',
    <String>[for (final (String id, _, _) in saved) id],
  );
  await options.setString('activeProfile', saved.first.$1);

  final _CountingProfilesController controller = _CountingProfilesController(
    storage: storage,
    options: options,
    roomHasher: ({required List<String> peers}) => peers.join('|'),
    peerIdDeriver: ({required key}) => 'peer-${key.first}',
  );
  await controller.init(const <String>[]);
  return controller;
}

extension on WidgetTester {
  Future<void> pumpProfileSettings({
    required FakeProfilesController profilesController,
    StateController? stateController,
  }) {
    return pumpPageInShell(
      this,
      const ProfileSettings(),
      providers: [
        ChangeNotifierProvider<ProfilesController>.value(
          value: profilesController,
        ),
        ChangeNotifierProvider<StateController>.value(
          value: stateController ?? StateController(),
        ),
        Provider<Telepathy>.value(value: _FakeTelepathy()),
      ],
    );
  }

  /// Shows the profiles section on its own page above a home page, and returns
  /// that page's route.
  Future<Route<void>> pushProfileSettingsPage(
    ProfilesController profilesController,
  ) async {
    final GlobalKey<NavigatorState> navigatorKey = GlobalKey<NavigatorState>();
    await pumpPageInShell(
      this,
      const Center(child: Text('Telepathy home')),
      navigatorKey: navigatorKey,
      providers: [
        ChangeNotifierProvider<ProfilesController>.value(
          value: profilesController,
        ),
        ChangeNotifierProvider<StateController>.value(
          value: StateController(),
        ),
        Provider<Telepathy>.value(value: _FakeTelepathy()),
      ],
    );
    final TpPageRoute<void> settings = TpPageRoute<void>(
      builder: (BuildContext context) =>
          const TestPage(child: ProfileSettings()),
    );
    unawaited(navigatorKey.currentState!.push(settings));
    await pumpAndSettle();
    return settings;
  }

  /// Opens the delete confirmation of the profile named [name] and presses
  /// its Delete button.
  Future<void> pressDeleteFor(String name) async {
    await tap(_deleteButtonFor(name));
    await pumpAndSettle();
    expect(find.text('Are you sure you want to delete this profile?'),
        findsOneWidget);
    await tap(buttonOf(find.text('Delete')));
    await pump();
  }

  Future<void> openCreateProfileDialog() async {
    await tap(_createProfileButton);
    await pumpAndSettle();
    expect(find.text('Create Profile'), findsOneWidget);
  }
}

/// Holds a storage operation in flight until the test lets it finish or
/// fail.
class _Gate {
  Completer<void>? _held;
  Object? _failure;
  int _waiting = 0;

  /// Whether an operation is waiting to be released.
  bool get hasWaiting => _waiting > 0;

  /// Makes operations wait until [release] is called.
  void hold() => _held ??= Completer<void>();

  /// Lets the waiting operations, and later ones, through.
  void release() {
    final Completer<void>? held = _held;
    _held = null;
    held?.complete();
  }

  /// Makes operations throw [failure] once they are let through, or succeed
  /// again when [failure] is null.
  void failWith(Object? failure) => _failure = failure;

  /// Awaited by a storage double before it performs the operation.
  Future<void> pass() async {
    final Completer<void>? held = _held;
    if (held != null) {
      _waiting += 1;
      await held.future;
      _waiting -= 1;
    }
    final Object? failure = _failure;
    if (failure != null) {
      throw failure;
    }
  }
}

/// Secure storage whose deletes can be held back or failed, like a system
/// keyring that is slow to answer or locked.
class _SlowSecureStorage extends FlutterSecureStorage {
  final _Gate _deletes = _Gate();

  /// Controls every [delete].
  _Gate get deletes => _deletes;

  @override
  Future<void> delete({
    required String key,
    AppleOptions? iOptions,
    AndroidOptions? aOptions,
    LinuxOptions? lOptions,
    WebOptions? webOptions,
    AppleOptions? mOptions,
    WindowsOptions? wOptions,
  }) async {
    await _deletes.pass();
    return super.delete(
      key: key,
      iOptions: iOptions,
      aOptions: aOptions,
      lOptions: lOptions,
      webOptions: webOptions,
      mOptions: mOptions,
      wOptions: wOptions,
    );
  }
}

/// Preferences whose writes of the profile index can be held back or
/// failed, like a slow or full disk.
class _SlowPreferences extends SharedPreferencesAsync {
  final _Gate _indexWrites = _Gate();

  /// Controls every write of the profile index.
  _Gate get indexWrites => _indexWrites;

  @override
  Future<void> setStringList(String key, List<String> value) async {
    if (key == 'profilesV2') {
      await _indexWrites.pass();
    }
    return super.setStringList(key, value);
  }
}

/// Counts deletes, because repeating one for a profile that is already gone
/// changes nothing a user can see.
class _CountingProfilesController extends ProfilesController {
  _CountingProfilesController({
    required super.storage,
    required super.options,
    required super.roomHasher,
    required super.peerIdDeriver,
  });

  int _deleteRequests = 0;

  /// How many times [removeProfile] was called.
  int get deleteRequests => _deleteRequests;

  @override
  Future<void> removeProfile(String id, {required Telepathy telepathy}) {
    _deleteRequests += 1;
    return super.removeProfile(id, telepathy: telepathy);
  }
}

class FakeProfilesController extends ProfilesController {
  FakeProfilesController()
      : super(
          storage: const FlutterSecureStorage(),
          options: SharedPreferencesAsync(),
          roomHasher: ({required List<String> peers}) => peers.join('|'),
        );

  final List<String> switchActiveCalls = <String>[];
  final List<String> removeCalls = <String>[];
  final List<String> createdNames = <String>[];
  String _activeProfile = '';
  bool _pending = false;
  int _nextProfileId = 0;
  Object? removeError;
  Object? createError;

  /// What the storage waits for before it creates a profile.
  Future<void>? creating;
  bool removeCommitsBeforeFailure = false;

  @override
  String get activeProfile => _activeProfile;

  @override
  bool get isIdentitySwitchPending => _pending;

  void addProfile(String nickname) {
    final id = 'profile-${_nextProfileId++}';
    profiles[id] = Profile(
      id: id,
      nickname: nickname,
      peerId: 'peer-$id',
      keypair: List<int>.filled(32, _nextProfileId),
      contacts: <String, Contact>{},
      rooms: <String, Room>{},
      blocked: <String, String?>{},
    );
    _activeProfile = _activeProfile.isEmpty ? id : _activeProfile;
    notifyListeners();
  }

  void setPending(bool value) {
    _pending = value;
    notifyListeners();
  }

  @override
  Future<String> createProfile(String nickname) async {
    createdNames.add(nickname);
    await creating;
    if (createError case final Object error) throw error;
    addProfile(nickname);
    return 'profile-${_nextProfileId - 1}';
  }

  @override
  Future<void> switchActiveProfile(
    String id, {
    required Telepathy telepathy,
  }) async {
    switchActiveCalls.add(id);
    _activeProfile = id;
    notifyListeners();
  }

  @override
  Future<void> removeProfile(String id, {required Telepathy telepathy}) async {
    removeCalls.add(id);
    if (removeCommitsBeforeFailure) {
      profiles.remove(id);
      notifyListeners();
    }
    final error = removeError;
    if (error != null) {
      throw error;
    }
    profiles.remove(id);
    if (_activeProfile == id && profiles.isNotEmpty) {
      _activeProfile = profiles.keys.first;
    }
    notifyListeners();
  }
}

class _FakeTelepathy implements Telepathy {
  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
