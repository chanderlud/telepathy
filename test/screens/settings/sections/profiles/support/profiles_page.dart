import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/screens/settings/sections/profiles.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../../support/control_finders.dart';
import '../../../../../support/test_page.dart';

/// The delete button in the list row of the profile named [name].
Finder deleteButtonFor(String name) => buttonOf(find.descendant(
      of: find.ancestor(of: find.text(name), matching: find.byType(Row)).first,
      matching: find.bySemanticsLabel('Delete Profile'),
    ));

final Finder createProfileButton =
    buttonOf(find.bySemanticsLabel('Create Profile'));

extension ProfilesPage on WidgetTester {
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
        Provider<Telepathy>.value(value: FakeTelepathy()),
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
        Provider<Telepathy>.value(value: FakeTelepathy()),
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
    await tap(deleteButtonFor(name));
    await pumpAndSettle();
    expect(find.text('Are you sure you want to delete this profile?'),
        findsOneWidget);
    await tap(buttonOf(find.text('Delete')));
    await pump();
  }

  Future<void> openCreateProfileDialog() async {
    await tap(createProfileButton);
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
      memberVolumes: <String, double>{},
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

class FakeTelepathy implements Telepathy {
  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
