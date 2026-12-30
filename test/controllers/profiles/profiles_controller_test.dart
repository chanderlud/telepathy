import 'dart:async';
import 'dart:convert';
import 'dart:math' show min;
import 'dart:typed_data';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter/services.dart' show PlatformException;
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/flutter/peer_ids.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';

import '../../support/native_rust_lib.dart';
import '../../support/preferences/refusing_preferences.dart';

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

  test('prepare rejection leaves active profile unchanged', () async {
    final fixture = await _fixture();
    fixture.telepathy.prepareError = StateError('invalid target');

    await expectLater(
      fixture.controller
          .switchActiveProfile('beta', telepathy: fixture.telepathy),
      throwsStateError,
    );

    expect(fixture.controller.activeProfile, 'alpha');
    expect(fixture.controller.isIdentitySwitchPending, isFalse);
    expect(await fixture.options.getString('activeProfile'), 'alpha');
    expect(fixture.telepathy.commits, 0);
  });

  test(
      'unavailable keychain starts a session-only profile and keeps saved ones',
      () async {
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    await options.setStringList('profilesV2', const <String>['alpha', 'beta']);
    await options.setString('activeProfile', 'alpha');
    final _UnavailableStorage storage = _UnavailableStorage();
    final ProfilesController controller = ProfilesController(
      storage: storage,
      options: options,
      roomHasher: _roomHash,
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
      storage: _UnavailableStorage(),
      options: options,
      roomHasher: _roomHash,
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
    final _ThrowingPreferences options = _ThrowingPreferences()
      ..failures.failIndexWrite = true;
    final ProfilesController controller = ProfilesController(
      storage: const FlutterSecureStorage(),
      options: options,
      roomHasher: _roomHash,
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
    final fixture = await _fixture();
    await fixture.storage.write(key: 'alpha-keypair', value: 'not-base64');
    await fixture.storage.write(
      key: 'beta-keypair',
      value: base64Encode(List<int>.filled(31, 2)),
    );
    final restarted = ProfilesController(
      storage: fixture.storage,
      options: fixture.options,
      roomHasher: _roomHash,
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

  test('persistence failure disposes prepared token and keeps active profile',
      () async {
    final fixture = await _fixture(options: _ThrowingPreferences());
    (fixture.options as _ThrowingPreferences).failures.failActiveWrite = true;

    await expectLater(
      fixture.controller
          .switchActiveProfile('beta', telepathy: fixture.telepathy),
      throwsA(isA<Object>()),
    );

    expect(fixture.controller.activeProfile, 'alpha');
    expect(await fixture.options.getString('activeProfile'), 'alpha');
    expect(fixture.telepathy.disposals, 1);
    expect(fixture.telepathy.commits, 0);
  });

  test('confirmed persistence selects memory target before synchronous commit',
      () async {
    final fixture = await _fixture();
    fixture.telepathy.onCommit = () {
      expect(fixture.controller.activeProfile, 'beta');
    };

    await fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);

    expect(await fixture.options.getString('activeProfile'), 'beta');
    expect(fixture.controller.activeProfile, 'beta');
    expect(fixture.telepathy.commits, 1);
  });

  test('switch remains pending until runtime-ready commit completes', () async {
    final fixture = await _fixture();
    fixture.telepathy.pauseCommit();
    var completed = false;
    final switching = fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy)
        .then((_) => completed = true);

    await fixture.telepathy.commitEntered.future;

    expect(fixture.controller.isIdentitySwitchPending, isTrue);
    expect(completed, isFalse);

    fixture.telepathy.releaseCommit();
    await switching;

    expect(fixture.controller.isIdentitySwitchPending, isFalse);
    expect(fixture.controller.activeProfile, 'beta');
    expect(await fixture.options.getString('activeProfile'), 'beta');
  });

  test('the backend gets every contact as it was last saved', () async {
    final fixture = await _fixture();
    final (String peerId, _) = generateKeys();

    final Contact contact = fixture.controller
        .addContact('Zoe', peerId, telepathy: fixture.telepathy);
    contact.setNickname(nickname: 'Zoë 🎧');
    await fixture.controller.saveContact(contact, telepathy: fixture.telepathy);

    expect(fixture.telepathy.updated.last, (peerId, 'Zoë 🎧'));
    final String saved =
        (await fixture.storage.read(key: 'alpha-contacts')) ?? '';
    expect(saved, contains('Zoë 🎧'));
  });

  test('a contact deleted while its change waits is not given to the backend',
      () async {
    final fixture = await _fixture();
    final (String peerId, _) = generateKeys();

    final Contact contact = fixture.controller
        .addContact('Tomás Ortega', peerId, telepathy: fixture.telepathy);
    fixture.controller.removeContact(contact);
    await fixture.controller.saveRooms();

    expect(fixture.telepathy.updated, isEmpty);
  });

  test('contacts saved during a profile switch stay with their profile',
      () async {
    final fixture = await _fixture();
    final (String colleague, _) = generateKeys();
    final (String sister, _) = generateKeys();
    fixture.telepathy
      ..pausePrepare()
      ..pauseCommit();
    final switching = fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);

    await fixture.telepathy.prepareEntered.future;
    fixture.controller
        .addContact('Colleague', colleague, telepathy: fixture.telepathy);
    fixture.telepathy.releasePrepare();
    await fixture.telepathy.commitEntered.future;
    fixture.controller
        .addContact('Mei Tanaka', sister, telepathy: fixture.telepathy);
    await pumpEventQueue();
    expect(fixture.telepathy.updated, isEmpty,
        reason: 'the backend still runs the previous identity');

    fixture.telepathy.releaseCommit();
    await switching;
    await fixture.controller.saveRooms();

    expect(fixture.telepathy.updated, <(String, String)>[
      (sister, 'Mei Tanaka'),
    ]);
    expect(
        await fixture.storage.read(key: 'alpha-contacts'), contains(colleague));
  });

  test('terminal commit failure keeps durable target and clears pending',
      () async {
    final fixture = await _fixture();
    fixture.telepathy.pauseCommit();
    final switching = fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);

    await fixture.telepathy.commitEntered.future;
    fixture.telepathy.commitError = StateError('runtime not ready');
    fixture.telepathy.releaseCommit();

    await expectLater(switching, throwsStateError);

    expect(fixture.controller.isIdentitySwitchPending, isFalse);
    expect(fixture.controller.activeProfile, 'beta');
    expect(await fixture.options.getString('activeProfile'), 'beta');
  });

  test('queued switches converge on latest target', () async {
    final fixture = await _fixture();
    fixture.telepathy.pausePrepare();
    final first = fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);
    final second = fixture.controller
        .switchActiveProfile('gamma', telepathy: fixture.telepathy);
    await fixture.telepathy.prepareEntered.future;
    fixture.telepathy.releasePrepare();
    await Future.wait(<Future<void>>[first, second]);

    expect(fixture.controller.activeProfile, 'gamma');
    expect(fixture.telepathy.commits, 2);
  });

  test('active deletion switches replacement before index removal', () async {
    final fixture = await _fixture();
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
    final fixture = await _fixture(options: _ThrowingPreferences());
    (fixture.options as _ThrowingPreferences).failures.failIndexWrite = true;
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
    final storage = _ThrowingStorage();
    final fixture = await _fixture(
      options: _ThrowingPreferences(),
      storage: storage,
    );
    final preferences = fixture.options as _ThrowingPreferences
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
      roomHasher: _roomHash,
    );
    await restarted.init(const <String>[]);

    expect(await storage.read(key: '$id-keypair'), isNull);
    expect(storage.deleteCalls, greaterThan(0));
    expect(
        await preferences.getStringList('profileDeletionTombstones'), isEmpty);
  });

  test('cleanup failure attempts later keys and tombstone retry clears it',
      () async {
    final storage = _ThrowingStorage();
    final fixture = await _fixture(storage: storage);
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
      roomHasher: _roomHash,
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
    final storage = _ThrowingStorage()..failDeleteKeys.add('gamma-contacts');
    final fixture = await _fixture(storage: storage);
    await storage.write(key: 'gamma-contacts', value: '{}');
    await expectLater(
      fixture.controller.removeProfile('gamma', telepathy: fixture.telepathy),
      throwsStateError,
    );

    Future<List<String>?> restart() async {
      final restarted = ProfilesController(
        storage: storage,
        options: fixture.options,
        roomHasher: _roomHash,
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
    final _UnavailableStorage storage = _UnavailableStorage();
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    final ProfilesController controller = ProfilesController(
      storage: storage,
      options: options,
      roomHasher: _roomHash,
    );
    await controller.init(const <String>[]);
    final _Telepathy telepathy = _Telepathy();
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

  test('profile data cannot be used before a profile is loaded', () {
    final ProfilesController controller = ProfilesController(
      storage: const FlutterSecureStorage(),
      options: SharedPreferencesAsync(),
      roomHasher: _roomHash,
    );

    expect(controller.isInitialized, isFalse);
    expect(controller.hasActiveProfile, isFalse);
    expect(() => controller.contacts, throwsStateError);
  });

  test('a save that ends after the controller is gone announces nothing',
      () async {
    final fixture = await _fixture();
    final Future<void> saved = fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);
    fixture.controller.dispose();

    await saved;

    expect(await fixture.options.getString('activeProfile'), 'beta');
  });

  test('deleting another profile leaves the active one in use', () async {
    final fixture = await _fixture();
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

  test('the active profile stays when it is not the first of the list',
      () async {
    final fixture = await _fixture();
    await fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);

    await fixture.controller
        .removeProfile('gamma', telepathy: fixture.telepathy);

    expect(fixture.controller.activeProfile, 'beta');
    expect(await fixture.options.getString('activeProfile'), 'beta');
    expect(fixture.telepathy.commits, 1);
  });

  test('a keychain that fails halfway leaves only the temporary profile',
      () async {
    final fixture = await _fixture(storage: _HalfReadableStorage());

    expect(fixture.controller.isSessionOnly, isTrue);
    expect(fixture.controller.currentProfile.nickname, 'Default');
    expect(fixture.controller.profiles, hasLength(1),
        reason: 'what is changed in a stored profile would be lost');
    expect(await fixture.options.getStringList('profilesV2'),
        const <String>['alpha', 'beta', 'gamma']);
  });

  test('a profile stays when the backend refuses the one that replaces it',
      () async {
    final fixture = await _fixture();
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
    final fixture = await _fixture();
    store.refused.add('profileDeletionTombstones');

    await expectLater(
        fixture.controller.removeProfile('gamma', telepathy: fixture.telepathy),
        throwsA(isA<PlatformException>()));

    expect(fixture.controller.profiles, contains('gamma'));
    expect(await fixture.storage.read(key: 'gamma-keypair'), isNotNull,
        reason: 'an interrupted deletion could not be finished later');
  });

  test('an unknown profile is neither opened nor deleted', () async {
    final fixture = await _fixture();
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

  test('a switch is announced when it starts and when it is over', () async {
    final fixture = await _fixture();
    final List<(String, bool)> announced = <(String, bool)>[];
    fixture.controller.addListener(() => announced.add((
          fixture.controller.activeProfile,
          fixture.controller.isIdentitySwitchPending,
        )));

    await fixture.controller
        .switchActiveProfile('beta', telepathy: fixture.telepathy);

    expect(announced, <(String, bool)>[('alpha', true), ('beta', false)]);
  });

  test('startup uses index as tombstone authority', () async {
    final fixture = await _fixture();
    await fixture.options.setStringList(
      'profileDeletionTombstones',
      const <String>['alpha', 'orphan'],
    );
    await fixture.storage.write(
        key: 'orphan-keypair', value: base64Encode(List<int>.filled(32, 9)));
    final restarted = ProfilesController(
      storage: fixture.storage,
      options: fixture.options,
      roomHasher: _roomHash,
    );

    await restarted.init(const <String>[]);

    expect(await fixture.storage.read(key: 'alpha-keypair'), isNotNull);
    expect(await fixture.storage.read(key: 'orphan-keypair'), isNull);
    expect(await fixture.options.getStringList('profileDeletionTombstones'),
        isEmpty);
  });

  test('sole active deletion commits replacement before old profile removal',
      () async {
    final fixture = await _fixture();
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
    final fixture = await _fixture();
    expect(fixture.controller.rooms.values.single.peerIds,
        hasLength(members.length));

    await fixture.controller.saveRooms();

    final restarted = await _fixture();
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

  group('blocked peers', () {
    Future<ProfilesController> reload() async {
      final ProfilesController controller = ProfilesController(
        storage: const FlutterSecureStorage(),
        options: SharedPreferencesAsync(),
        roomHasher: _roomHash,
      );
      await controller.init(const <String>[]);
      return controller;
    }

    test('a block outlives a restart and stays with its profile', () async {
      final fixture = await _fixture();
      final ProfilesController controller = fixture.controller;
      final _Telepathy telepathy = fixture.telepathy;
      final String friend = generateKeys().$1;
      final String stranger = generateKeys().$1;
      controller.addContact('Zoë Okafor-Ståhl', friend, telepathy: telepathy);
      final Room room =
          controller.addRoom('Friday Retro', <String>[friend, stranger]);

      await controller.blockPeer(friend, telepathy: telepathy);
      await controller.blockPeer(stranger, telepathy: telepathy);

      expect(telepathy.blocks, <String>['block $friend', 'block $stranger']);
      expect(controller.contacts, isEmpty);
      expect(controller.rooms[room.id]?.peerIds, <String>[friend, stranger]);

      final ProfilesController restarted = await reload();
      expect(restarted.blocked,
          <String, String?>{friend: 'Zoë Okafor-Ståhl', stranger: null});
      expect(restarted.contacts, isEmpty);
      expect(restarted.profiles['beta']!.blocked, isEmpty);

      await restarted.switchActiveProfile('beta', telepathy: telepathy);
      expect(telepathy.switchedBlocked, isEmpty);
      await restarted.switchActiveProfile('alpha', telepathy: telepathy);
      expect(telepathy.switchedBlocked, <String>[friend, stranger]);

      await restarted.unblockPeer(friend, telepathy: telepathy);
      expect(telepathy.blocks.last, 'unblock $friend');
      expect((await reload()).blocked.keys, <String>[stranger]);

      await restarted.removeProfile('alpha', telepathy: telepathy);
      expect(await fixture.storage.read(key: 'alpha-blocked'), isNull);
    });

    test('finds a peer whose ID is written another way', () async {
      final fixture = await _fixture();
      final String peerId = generateKeys().$1;
      final String base32 = _base32(peerId);
      expect(fixture.controller.isValidPeerId(base32), isTrue);

      await fixture.controller.blockPeer(base32, telepathy: fixture.telepathy);

      expect(fixture.controller.blocked.keys, <String>[peerId]);
      expect(
          fixture.controller.blockedAmong(<String>[base32]), <String>[peerId]);
    });

    test('a contact that is also blocked is not loaded', () async {
      final fixture = await _fixture();
      final String friend = generateKeys().$1;
      fixture.controller
          .addContact('Mei Tanaka', friend, telepathy: fixture.telepathy);
      await fixture.controller.saveRooms();
      // The app stopped between saving the block and saving the contacts.
      await fixture.storage
          .write(key: 'alpha-blocked', value: jsonEncode({friend: {}}));

      final ProfilesController restarted = await reload();

      expect(restarted.blocked.keys, <String>[friend]);
      expect(restarted.contacts, isEmpty);
    });

    test('a block during a profile switch stays with the profile it was for',
        () async {
      final fixture = await _fixture();
      final String peerId = generateKeys().$1;
      fixture.telepathy.pausePrepare();
      final Future<void> switching = fixture.controller
          .switchActiveProfile('beta', telepathy: fixture.telepathy);
      await fixture.telepathy.prepareEntered.future;

      final Future<void> blocking =
          fixture.controller.blockPeer(peerId, telepathy: fixture.telepathy);
      fixture.telepathy.releasePrepare();
      await switching;
      await blocking;

      expect(fixture.telepathy.blocks, isEmpty);
      final ProfilesController restarted = await reload();
      expect(restarted.profiles['alpha']!.blocked.keys, <String>[peerId]);
      expect(restarted.profiles['beta']!.blocked, isEmpty);
    });

    test('an unblock during a profile switch stays with the profile it was for',
        () async {
      final fixture = await _fixture();
      final ProfilesController controller = fixture.controller;
      final String peerId = generateKeys().$1;
      await controller.switchActiveProfile('beta',
          telepathy: fixture.telepathy);
      await controller.blockPeer(peerId, telepathy: fixture.telepathy);
      await controller.switchActiveProfile('alpha',
          telepathy: fixture.telepathy);
      await controller.blockPeer(peerId, telepathy: fixture.telepathy);
      fixture.telepathy
        ..blocks.clear()
        ..pausePrepare();
      final Future<void> switching =
          controller.switchActiveProfile('beta', telepathy: fixture.telepathy);
      await pumpEventQueue();

      final Future<void> unblocking =
          controller.unblockPeer(peerId, telepathy: fixture.telepathy);
      fixture.telepathy.releasePrepare();
      await switching;
      await unblocking;

      expect(fixture.telepathy.blocks, isEmpty);
      final ProfilesController restarted = await reload();
      expect(restarted.profiles['alpha']!.blocked, isEmpty);
      expect(restarted.profiles['beta']!.blocked.keys, <String>[peerId]);
    });

    test('a block is complete only once the backend has ended the call',
        () async {
      final fixture = await _fixture();
      final Completer<void> callEnded = Completer<void>();
      fixture.telepathy.blockRelease = callEnded.future;
      bool complete = false;

      final Future<void> blocking = fixture.controller
          .blockPeer(generateKeys().$1, telepathy: fixture.telepathy)
          .then((_) => complete = true);
      await pumpEventQueue();
      expect(complete, isFalse);

      callEnded.complete();
      await blocking;
    });

    test('a block during a profile switch that fails reaches the backend',
        () async {
      final fixture = await _fixture();
      final String peerId = generateKeys().$1;
      fixture.telepathy
        ..prepareError = StateError('a call is active')
        ..pausePrepare();
      final Future<void> switching = expectLater(
          fixture.controller
              .switchActiveProfile('beta', telepathy: fixture.telepathy),
          throwsStateError);
      await fixture.telepathy.prepareEntered.future;

      final Future<void> blocking =
          fixture.controller.blockPeer(peerId, telepathy: fixture.telepathy);
      fixture.telepathy.releasePrepare();
      await switching;
      await blocking;

      expect(fixture.telepathy.blocks, <String>['block $peerId']);
    });

    test('a slow save delays neither a block nor its way to the store',
        () async {
      final _HeldStorage storage = _HeldStorage();
      final fixture = await _fixture(storage: storage);
      final ProfilesController controller = fixture.controller;
      final String peerId = generateKeys().$1;
      storage.hold();
      final Future<void> saving = controller.saveRooms();

      final Future<void> blocking =
          controller.blockPeer(peerId, telepathy: fixture.telepathy);
      await pumpEventQueue();
      expect(fixture.telepathy.blocks, <String>['block $peerId']);
      expect(storage.written, <String>['alpha-rooms']);

      // A phone app is left while the first save is still under way.
      controller.saveNow();
      expect(storage.written,
          <String>['alpha-rooms', 'alpha-blocked', 'alpha-contacts']);

      final Future<void> unblocking =
          controller.unblockPeer(peerId, telepathy: fixture.telepathy);
      await pumpEventQueue();
      expect(fixture.telepathy.blocks.last, 'unblock $peerId');

      storage.release();
      await Future.wait(<Future<void>>[saving, blocking, unblocking]);
      expect((await reload()).blocked, isEmpty);
    });

    test('a block ahead of a waiting profile switch is for the first profile',
        () async {
      final _HeldStorage storage = _HeldStorage();
      final fixture = await _fixture(storage: storage);
      final String peerId = generateKeys().$1;
      storage.hold();
      final Future<void> saving = fixture.controller.saveRooms();
      final Future<void> switching = fixture.controller
          .switchActiveProfile('beta', telepathy: fixture.telepathy);

      final Future<void> blocking =
          fixture.controller.blockPeer(peerId, telepathy: fixture.telepathy);
      await pumpEventQueue();
      expect(fixture.telepathy.blocks, <String>['block $peerId']);

      storage.release();
      await Future.wait(<Future<void>>[saving, switching, blocking]);
      expect(fixture.controller.activeProfile, 'beta');
      expect(fixture.telepathy.switchedBlocked, isEmpty);
      expect(
          (await reload()).profiles['alpha']!.blocked.keys, <String>[peerId]);
    });
  });
}

String _roomHash({required List<String> peers}) => peers.join('|');

/// The other form in which the backend reads the hexadecimal [peerId].
String _base32(String peerId) {
  const String alphabet = 'abcdefghijklmnopqrstuvwxyz234567';
  final String bits = <String>[
    for (int i = 0; i < peerId.length; i++)
      int.parse(peerId[i], radix: 16).toRadixString(2).padLeft(4, '0'),
  ].join();
  return <String>[
    for (int i = 0; i < bits.length; i += 5)
      alphabet[int.parse(
          bits.substring(i, min(i + 5, bits.length)).padRight(5, '0'),
          radix: 2)],
  ].join();
}

Future<
    ({
      ProfilesController controller,
      SharedPreferencesAsync options,
      FlutterSecureStorage storage,
      _Telepathy telepathy
    })> _fixture({
  SharedPreferencesAsync? options,
  FlutterSecureStorage? storage,
}) async {
  final secureStorage = storage ?? const FlutterSecureStorage();
  final prefs = options ?? SharedPreferencesAsync();
  for (final (String id, int byte) in <(String, int)>[
    ('alpha', 1),
    ('beta', 2),
    ('gamma', 3),
  ]) {
    await secureStorage.write(
      key: '$id-keypair',
      value: base64Encode(List<int>.filled(32, byte)),
    );
    await secureStorage.write(key: '$id-peerId', value: '$id-peer');
    await secureStorage.write(key: '$id-nickname', value: id);
  }
  await prefs
      .setStringList('profilesV2', const <String>['alpha', 'beta', 'gamma']);
  await prefs.setString('activeProfile', 'alpha');
  final controller = ProfilesController(
    storage: secureStorage,
    options: prefs,
    roomHasher: _roomHash,
  );
  await controller.init(const <String>[]);
  return (
    controller: controller,
    options: prefs,
    storage: secureStorage,
    telepathy: _Telepathy(),
  );
}

class _Prepared implements PreparedIdentitySwitch {
  _Prepared(this.onDispose, this.onCommit);
  final void Function() onDispose;
  final Future<void> Function() onCommit;

  @override
  Future<void> commit() => onCommit();

  @override
  void dispose() => onDispose();

  @override
  bool get isDisposed => false;
}

class _Telepathy implements Telepathy {
  int commits = 0;
  int disposals = 0;

  /// The peer id and nickname of each contact given to `updateContact`.
  final List<(String, String)> updated = <(String, String)>[];

  /// The calls to `blockPeer` and `unblockPeer`, in order.
  final List<String> blocks = <String>[];

  /// What `blockPeer` waits for before it returns.
  Future<void>? blockRelease;
  List<String>? switchedBlocked;
  Object? prepareError;
  Object? commitError;
  void Function()? onCommit;
  final Completer<void> prepareEntered = Completer<void>();
  final Completer<void> commitEntered = Completer<void>();
  Completer<void>? _prepareRelease;
  Completer<void>? _commitRelease;

  void pausePrepare() => _prepareRelease = Completer<void>();
  void releasePrepare() => _prepareRelease!.complete();
  void pauseCommit() => _commitRelease = Completer<void>();
  void releaseCommit() => _commitRelease!.complete();

  @override
  Future<PreparedIdentitySwitch> prepareIdentitySwitch(
      {required List<int> targetKey,
      required List<Contact> targetContacts,
      required List<String> targetBlocked}) async {
    if (!prepareEntered.isCompleted) prepareEntered.complete();
    await _prepareRelease?.future;
    final error = prepareError;
    if (error != null) throw error;
    switchedBlocked = targetBlocked;
    return _Prepared(() => disposals += 1, _commit);
  }

  Future<void> _commit() async {
    commits += 1;
    if (!commitEntered.isCompleted) commitEntered.complete();
    await _commitRelease?.future;
    final error = commitError;
    if (error != null) throw error;
    onCommit?.call();
  }

  @override
  void updateContact({required Contact contact}) =>
      updated.add((contact.peerId(), contact.nickname()));

  @override
  Future<void> blockPeer({required String peerId}) async {
    blocks.add('block $peerId');
    await blockRelease;
  }

  @override
  void unblockPeer({required String peerId}) => blocks.add('unblock $peerId');

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class _ThrowingPreferences extends SharedPreferencesAsync {
  final _ThrowingPreferencesFailures failures = _ThrowingPreferencesFailures();

  @override
  Future<void> setString(String key, String value) {
    if (failures.failActiveWrite && key == 'activeProfile') {
      throw StateError('active profile write failed');
    }
    return super.setString(key, value);
  }

  @override
  Future<void> setStringList(String key, List<String> value) {
    if (failures.failIndexWrite && key == 'profilesV2') {
      failures.failIndexWrite = false;
      throw StateError('profile index write failed');
    }
    return super.setStringList(key, value);
  }
}

class _ThrowingPreferencesFailures {
  bool failActiveWrite = false;
  bool failIndexWrite = false;
}

/// Keeps every write that starts after [hold] open until [release].
class _HeldStorage extends FlutterSecureStorage {
  Completer<void>? _released;

  /// The keys written since [hold], in order.
  final List<String> written = <String>[];

  void hold() => _released = Completer<void>();

  void release() => _released!.complete();

  @override
  Future<void> write({
    required String key,
    required String? value,
    AppleOptions? iOptions,
    AndroidOptions? aOptions,
    LinuxOptions? lOptions,
    WebOptions? webOptions,
    AppleOptions? mOptions,
    WindowsOptions? wOptions,
  }) async {
    if (_released case final Completer<void> released) {
      written.add(key);
      await released.future;
    }
    await super.write(key: key, value: value);
  }
}

/// Stands in for the platform keychain refusing the app, as the macOS data
/// protection keychain does for a build without a keychain entitlement.
class _UnavailableStorage extends FlutterSecureStorage {
  int _writes = 0;

  /// How many times the controller tried to write to the keychain.
  int get writes => _writes;

  static PlatformException _refusal() => PlatformException(
        code: 'Unexpected security result code',
        message: "Code: -34018, Message: A required entitlement isn't present.",
        details: -34018,
      );

  @override
  Future<String?> read({
    required String key,
    AppleOptions? iOptions,
    AndroidOptions? aOptions,
    LinuxOptions? lOptions,
    WebOptions? webOptions,
    AppleOptions? mOptions,
    WindowsOptions? wOptions,
  }) async =>
      throw _refusal();

  @override
  Future<void> write({
    required String key,
    required String? value,
    AppleOptions? iOptions,
    AndroidOptions? aOptions,
    LinuxOptions? lOptions,
    WebOptions? webOptions,
    AppleOptions? mOptions,
    WindowsOptions? wOptions,
  }) async {
    _writes += 1;
    throw _refusal();
  }

  @override
  Future<void> delete({
    required String key,
    AppleOptions? iOptions,
    AndroidOptions? aOptions,
    LinuxOptions? lOptions,
    WebOptions? webOptions,
    AppleOptions? mOptions,
    WindowsOptions? wOptions,
  }) async =>
      throw _refusal();
}

/// A keychain that closes after the first profile was read.
class _HalfReadableStorage extends FlutterSecureStorage {
  @override
  Future<String?> read({
    required String key,
    AppleOptions? iOptions,
    AndroidOptions? aOptions,
    LinuxOptions? lOptions,
    WebOptions? webOptions,
    AppleOptions? mOptions,
    WindowsOptions? wOptions,
  }) {
    if (!key.startsWith('alpha-')) throw _UnavailableStorage._refusal();
    return super.read(key: key);
  }
}

class _ThrowingStorage extends FlutterSecureStorage {
  bool failDeletes = false;
  int deleteCalls = 0;
  final Set<String> failDeleteKeys = <String>{};
  final List<String> deletedKeys = <String>[];

  @override
  Future<void> delete({
    required String key,
    AppleOptions? iOptions,
    AndroidOptions? aOptions,
    LinuxOptions? lOptions,
    WebOptions? webOptions,
    AppleOptions? mOptions,
    WindowsOptions? wOptions,
  }) {
    deleteCalls += 1;
    deletedKeys.add(key);
    if (failDeletes || failDeleteKeys.contains(key)) {
      throw StateError('secure storage delete failed');
    }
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
