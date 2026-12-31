import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/core/rust/flutter/peer_ids.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/models/index.dart';

import '../../support/native_rust_lib.dart';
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

  test(
      'unavailable keychain starts a session-only profile and keeps saved ones',
      () async {
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    await options.setStringList('profilesV2', const <String>['alpha', 'beta']);
    await options.setString('activeProfile', 'alpha');
    final UnavailableStorage storage = UnavailableStorage();
    final ProfilesController controller = ProfilesController(
      storage: storage,
      options: options,
      roomHasher: joinedRoomHash,
    );

    await controller.init(const <String>[]);

    expect(controller.isInitialized, isTrue);
    expect(controller.isSessionOnly, isTrue);
    expect(controller.currentProfile.nickname, 'Default');
    expect(controller.peerId, isNotEmpty);
    expect(controller.keypair, hasLength(ProfilesController.identityKeyLength));

    final String added = await controller.createProfile('Mira Okafor-Ståhl');
    expect(controller.profiles[added]?.nickname, 'Mira Okafor-Ståhl');
    expect(controller.profiles[added]?.peerId, isNot(controller.peerId));
    expect(controller.profiles, hasLength(2));

    // The saved profiles must survive for the next start with a working
    // keychain, so neither the index nor the keychain is written.
    expect(await options.getStringList('profilesV2'),
        const <String>['alpha', 'beta']);
    expect(await options.getString('activeProfile'), 'alpha');
    expect(storage.writes, 0);
  });

  test(
      'unavailable keychain on first start keeps the temporary profile unsaved',
      () async {
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    final ProfilesController controller = ProfilesController(
      storage: UnavailableStorage(),
      options: options,
      roomHasher: joinedRoomHash,
    );

    await controller.init(const <String>[]);

    expect(controller.isSessionOnly, isTrue);
    expect(controller.hasActiveProfile, isTrue);
    expect(controller.keypair, hasLength(ProfilesController.identityKeyLength));
    expect(
      await options.getStringList('profilesV2') ?? const <String>[],
      isNot(contains(controller.activeProfile)),
    );
    expect(await options.getString('activeProfile'), isNull);
  });

  test('a preferences failure at startup still fails init', () async {
    final ThrowingPreferences options = ThrowingPreferences()
      ..failures.failIndexWrite = true;
    final ProfilesController controller = ProfilesController(
      storage: const FlutterSecureStorage(),
      options: options,
      roomHasher: joinedRoomHash,
    );

    await expectLater(
      controller.init(const <String>[]),
      throwsA(isA<StateError>()),
    );
    expect(controller.isSessionOnly, isFalse);
    expect(controller.isInitialized, isFalse);
  });

  test('invalid persisted keypairs are excluded and index is repaired',
      () async {
    final fixture = await profilesFixture();
    await fixture.storage.write(key: 'alpha-keypair', value: 'not-base64');
    await fixture.storage.write(
      key: 'beta-keypair',
      value: base64Encode(List<int>.filled(31, 2)),
    );
    final restarted = ProfilesController(
      storage: fixture.storage,
      options: fixture.options,
      roomHasher: joinedRoomHash,
    );

    await restarted.init(const <String>[]);

    expect(restarted.profiles.keys, const <String>['gamma']);
    expect(restarted.activeProfile, 'gamma');
    expect(
      await fixture.options.getStringList('profilesV2'),
      const <String>['gamma'],
    );
    expect(await fixture.storage.read(key: 'alpha-keypair'), 'not-base64');
    expect(await fixture.storage.read(key: 'beta-keypair'), isNotNull);
  });

  test('profile data cannot be used before a profile is loaded', () {
    final ProfilesController controller = ProfilesController(
      storage: const FlutterSecureStorage(),
      options: SharedPreferencesAsync(),
      roomHasher: joinedRoomHash,
    );

    expect(controller.isInitialized, isFalse);
    expect(controller.hasActiveProfile, isFalse);
    expect(() => controller.contacts, throwsStateError);
  });

  test('a keychain that fails halfway leaves only the temporary profile',
      () async {
    final fixture = await profilesFixture(storage: HalfReadableStorage());

    expect(fixture.controller.isSessionOnly, isTrue);
    expect(fixture.controller.currentProfile.nickname, 'Default');
    expect(fixture.controller.profiles, hasLength(1),
        reason: 'what is changed in a stored profile would be lost');
    expect(await fixture.options.getStringList('profilesV2'),
        const <String>['alpha', 'beta', 'gamma']);
  });

  test('startup uses index as tombstone authority', () async {
    final fixture = await profilesFixture();
    await fixture.options.setStringList(
      'profileDeletionTombstones',
      const <String>['alpha', 'orphan'],
    );
    await fixture.storage.write(
        key: 'orphan-keypair', value: base64Encode(List<int>.filled(32, 9)));
    final restarted = ProfilesController(
      storage: fixture.storage,
      options: fixture.options,
      roomHasher: joinedRoomHash,
    );

    await restarted.init(const <String>[]);

    expect(await fixture.storage.read(key: 'alpha-keypair'), isNotNull);
    expect(await fixture.storage.read(key: 'orphan-keypair'), isNull);
    expect(await fixture.options.getStringList('profileDeletionTombstones'),
        isEmpty);
  });

  test('a saved room over the member limit survives a load and a save',
      () async {
    final members = [
      for (int i = 0; i <= Room.maxMembers; i++) generateKeys().$1,
    ];
    const storage = FlutterSecureStorage();
    await storage.write(
      key: 'alpha-rooms',
      value: jsonEncode({
        'town-hall': {'nickname': 'Town hall', 'peerIds': members},
      }),
    );
    final fixture = await profilesFixture();
    expect(fixture.controller.rooms.values.single.peerIds,
        hasLength(members.length));

    await fixture.controller.saveRooms();

    final restarted = await profilesFixture();
    final Room room = restarted.controller.rooms.values.single;
    expect(room.nickname, 'Town hall');
    expect(room.peerIds, members);
  });

  group('a profile stored with the peer ID of another key', () {
    late String peerId;
    late String friendId;

    setUp(() async {
      final Uint8List key;
      (peerId, key) = generateKeys();
      (friendId, _) = generateKeys();
      const storage = FlutterSecureStorage();
      await storage.write(key: 'home-keypair', value: base64Encode(key));
      await storage.write(key: 'home-peerId', value: generateKeys().$1);
      await storage.write(key: 'home-nickname', value: 'Zoë at home');
      await storage.write(
        key: 'home-contacts',
        value: jsonEncode({
          'friend': {'nickname': 'Łukasz', 'peerId': friendId},
        }),
      );
      await SharedPreferencesAsync()
          .setStringList('profilesV2', const <String>['home']);
    });

    Future<ProfilesController> load() async {
      final controller = ProfilesController(
        storage: const FlutterSecureStorage(),
        options: SharedPreferencesAsync(),
      );
      await controller.init(const <String>[]);
      return controller;
    }

    test('is shown with the peer ID of its own key', () async {
      expect((await load()).peerId, peerId);
    });

    test('keeps its key, its contacts and its place in the list', () async {
      final String? savedKey =
          await const FlutterSecureStorage().read(key: 'home-keypair');

      final ProfilesController controller = await load();

      expect(controller.profiles.keys, <String>['home']);
      expect(base64Encode(controller.profiles['home']!.keypair), savedKey);
      expect(controller.contacts['friend']?.peerId(), friendId);
      expect(await SharedPreferencesAsync().getStringList('profilesV2'),
          <String>['home']);
    });
  });
}
