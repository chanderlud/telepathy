import 'package:flutter/services.dart' show PlatformException;
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/core/rust/frb_generated.dart';

import '../../support/native_rust_lib.dart';
import '../../support/preferences/refusing_preferences.dart';
import 'support/failing_stores.dart';
import 'support/profiles_fixture.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  // Profile creation generates real identity keys through the Rust core.
  setUpAll(initNativeRustLib);

  tearDownAll(RustLib.dispose);

  setUp(() {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  test('active deletion switches replacement before index removal', () async {
    final fixture = await profilesFixture();
    fixture.telepathy.onCommit = () {
      expect(fixture.controller.activeProfile, 'beta');
      expect(fixture.controller.profiles, contains('alpha'));
    };

    await fixture.controller
        .removeProfile('alpha', telepathy: fixture.telepathy);

    expect(fixture.controller.activeProfile, 'beta');
    expect(fixture.controller.profiles, isNot(contains('alpha')));
  });

  test('index persistence failure preserves profile map and storage', () async {
    final fixture = await profilesFixture(options: ThrowingPreferences());
    (fixture.options as ThrowingPreferences).failures.failIndexWrite = true;
    final keyBefore = await fixture.storage.read(key: 'gamma-keypair');

    await expectLater(
      fixture.controller.removeProfile('gamma', telepathy: fixture.telepathy),
      throwsA(isA<Object>()),
    );

    expect(fixture.controller.profiles, contains('gamma'));
    expect(await fixture.storage.read(key: 'gamma-keypair'), keyBefore);
  });

  test('failed creation cleanup is tombstoned and retried at startup',
      () async {
    final storage = ThrowingStorage();
    final fixture = await profilesFixture(
      options: ThrowingPreferences(),
      storage: storage,
    );
    final preferences = fixture.options as ThrowingPreferences
      ..failures.failIndexWrite = true;
    storage.failDeletes = true;

    await expectLater(
      fixture.controller.createProfile('Cleanup Retry'),
      throwsA(isA<Object>()),
    );

    final tombstones =
        await preferences.getStringList('profileDeletionTombstones');
    expect(tombstones, hasLength(1));
    final id = tombstones!.single;
    expect(fixture.controller.profiles, isNot(contains(id)));
    expect(await preferences.getStringList('profilesV2'),
        const <String>['alpha', 'beta', 'gamma']);
    // The keypair was written before the index write failed, and the failed
    // cleanup left it behind for the tombstone retry to remove.
    expect(await storage.read(key: '$id-keypair'), isNotNull);

    storage.failDeletes = false;
    final restarted = ProfilesController(
      storage: storage,
      options: preferences,
      roomHasher: joinedRoomHash,
    );
    await restarted.init(const <String>[]);

    expect(await storage.read(key: '$id-keypair'), isNull);
    expect(storage.deleteCalls, greaterThan(0));
    expect(
        await preferences.getStringList('profileDeletionTombstones'), isEmpty);
  });

  test('cleanup failure attempts later keys and tombstone retry clears it',
      () async {
    final storage = ThrowingStorage();
    final fixture = await profilesFixture(storage: storage);
    storage.failDeleteKeys.add('gamma-keypair');

    await expectLater(
      fixture.controller.removeProfile('gamma', telepathy: fixture.telepathy),
      throwsStateError,
    );

    expect(
      storage.deletedKeys,
      const <String>[
        'gamma-keypair',
        'gamma-peerId',
        'gamma-contacts',
        'gamma-rooms',
        'gamma-blocked',
        'gamma-memberVolumes',
        'gamma-nickname',
      ],
    );
    expect(fixture.controller.profiles, isNot(contains('gamma')));
    expect(
      await fixture.options.getStringList('profileDeletionTombstones'),
      const <String>['gamma'],
    );

    storage.failDeleteKeys.clear();
    final restarted = ProfilesController(
      storage: storage,
      options: fixture.options,
      roomHasher: joinedRoomHash,
    );
    await restarted.init(const <String>[]);

    expect(
      await fixture.options.getStringList('profileDeletionTombstones'),
      isEmpty,
    );
    expect(await storage.read(key: 'gamma-keypair'), isNull);
  });

  test('a deletion that fails again at startup is kept for the next one',
      () async {
    final storage = ThrowingStorage()..failDeleteKeys.add('gamma-contacts');
    final fixture = await profilesFixture(storage: storage);
    await storage.write(key: 'gamma-contacts', value: '{}');
    await expectLater(
      fixture.controller.removeProfile('gamma', telepathy: fixture.telepathy),
      throwsStateError,
    );

    Future<List<String>?> restart() async {
      final restarted = ProfilesController(
        storage: storage,
        options: fixture.options,
        roomHasher: joinedRoomHash,
      );
      await restarted.init(const <String>[]);
      expect(restarted.profiles.keys, <String>['alpha', 'beta']);
      return fixture.options.getStringList('profileDeletionTombstones');
    }

    expect(await restart(), <String>['gamma']);
    expect(await storage.read(key: 'gamma-contacts'), isNotNull);
    storage.failDeleteKeys.clear();
    expect(await restart(), isEmpty);
    expect(await storage.read(key: 'gamma-contacts'), isNull);
  });

  test('a session-only profile can be left, deleted and is not stored',
      () async {
    final UnavailableStorage storage = UnavailableStorage();
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    final ProfilesController controller = ProfilesController(
      storage: storage,
      options: options,
      roomHasher: joinedRoomHash,
    );
    await controller.init(const <String>[]);
    final ScriptedTelepathy telepathy = ScriptedTelepathy();
    final int writesAtStartup = storage.writes;
    final String first = controller.activeProfile;
    final String second = await controller.createProfile('Mira Okafor-Ståhl');

    await controller.removeProfile(first, telepathy: telepathy);

    expect(controller.activeProfile, second);
    expect(controller.profiles.keys, <String>[second]);
    expect(await controller.loadContacts(second), isEmpty);
    expect(storage.writes, writesAtStartup);
    expect(await options.getStringList('profilesV2') ?? <String>[],
        isNot(contains(second)));
    expect(await options.getString('activeProfile'), isNull);
  });

  test('deleting another profile leaves the active one in use', () async {
    final fixture = await profilesFixture();
    int notifications = 0;
    fixture.controller.addListener(() => notifications++);

    await fixture.controller
        .removeProfile('gamma', telepathy: fixture.telepathy);

    expect(fixture.controller.activeProfile, 'alpha');
    expect(fixture.telepathy.commits, 0);
    expect(fixture.controller.profiles.keys, <String>['alpha', 'beta']);
    expect(notifications, 1);
    expect(await fixture.options.getStringList('profileDeletionTombstones'),
        isEmpty,
        reason: 'nothing is left to clean up');
  });

  test('a profile stays when the backend refuses the one that replaces it',
      () async {
    final fixture = await profilesFixture();
    fixture.telepathy.prepareError = StateError('in a call');

    await expectLater(
        fixture.controller.removeProfile('alpha', telepathy: fixture.telepathy),
        throwsStateError);

    expect(fixture.controller.activeProfile, 'alpha');
    expect(fixture.controller.profiles, contains('alpha'));
    expect(await fixture.storage.read(key: 'alpha-keypair'), isNotNull);
    expect(
        await fixture.options.getStringList('profilesV2'), contains('alpha'));
  });

  test('a profile stays when its deletion cannot be recorded', () async {
    final RefusingPreferences store = RefusingPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    final fixture = await profilesFixture();
    store.refused.add('profileDeletionTombstones');

    await expectLater(
        fixture.controller.removeProfile('gamma', telepathy: fixture.telepathy),
        throwsA(isA<PlatformException>()));

    expect(fixture.controller.profiles, contains('gamma'));
    expect(await fixture.storage.read(key: 'gamma-keypair'), isNotNull,
        reason: 'an interrupted deletion could not be finished later');
  });

  test('an unknown profile is neither opened nor deleted', () async {
    final fixture = await profilesFixture();
    int notifications = 0;
    fixture.controller.addListener(() => notifications++);

    await fixture.controller
        .switchActiveProfile('nobody', telepathy: fixture.telepathy);
    await fixture.controller
        .switchActiveProfile('alpha', telepathy: fixture.telepathy);
    await fixture.controller
        .removeProfile('nobody', telepathy: fixture.telepathy);

    expect(fixture.controller.activeProfile, 'alpha');
    expect(fixture.controller.profiles, hasLength(3));
    expect(notifications, 0);
    expect(fixture.telepathy.commits, 0);
    expect(await fixture.options.getStringList('profileDeletionTombstones'),
        isEmpty);
  });

  test('sole active deletion commits replacement before old profile removal',
      () async {
    final fixture = await profilesFixture();
    await fixture.controller
        .removeProfile('beta', telepathy: fixture.telepathy);
    await fixture.controller
        .removeProfile('gamma', telepathy: fixture.telepathy);
    late String replacementId;
    fixture.telepathy.onCommit = () {
      replacementId = fixture.controller.activeProfile;
      expect(replacementId, isNot('alpha'));
      expect(fixture.controller.profiles, contains('alpha'));
      expect(fixture.controller.profiles, contains(replacementId));
    };

    await fixture.controller
        .removeProfile('alpha', telepathy: fixture.telepathy);

    expect(fixture.telepathy.commits, 1);
    expect(fixture.controller.activeProfile, replacementId);
    expect(fixture.controller.profiles.keys, <String>[replacementId]);
  });
}
