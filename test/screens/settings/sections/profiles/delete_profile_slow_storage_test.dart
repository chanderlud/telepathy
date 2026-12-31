import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/calls/accept_call_prompt.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/screens/settings/sections/profiles.dart';

import '../../../../support/control_finders.dart';
import '../../../../support/fake_contact.dart';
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

      await tester.tap(deleteButtonFor('Zoë’s Desktop'));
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

      await tester.tap(deleteButtonFor('Work Laptop'));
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
