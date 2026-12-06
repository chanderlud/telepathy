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
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/screens/settings/sections/profiles.dart';

import '../../../support/control_finders.dart';
import '../../../support/test_page.dart';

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

    // The notice keeps the 4 s the snackbar it replaced stayed up for.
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

  Future<void> openCreateProfileDialog() async {
    await tap(_createProfileButton);
    await pumpAndSettle();
    expect(find.text('Create Profile'), findsOneWidget);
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
