import 'dart:async';
import 'dart:convert';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/flutter/peer_ids.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';

import '../../support/native_rust_lib.dart';

/// The disk below both stores. Of several writes that are out at once, the
/// newest is finished first, as a store may do.
class _Disk {
  final List<(void Function(), Completer<void>)> _waiting =
      <(void Function(), Completer<void>)>[];

  /// How many more writes finish before the power goes. Null means all.
  int? writesLeft;

  /// Completes when a write is lost to the power cut.
  Completer<void> powerCut = Completer<void>();

  bool get idle => _waiting.isEmpty;

  /// The record whose next write fails, as on a full disk.
  String? refused;

  Future<void> write(String key, void Function() apply) async {
    if (key == refused) {
      refused = null;
      throw StateError('no space left for $key');
    }
    final Completer<void> done = Completer<void>();
    _waiting.add((apply, done));
    Timer.run(_finishOne);
    await done.future;
  }

  void _finishOne() {
    if (writesLeft == 0) {
      if (!powerCut.isCompleted) powerCut.complete();
      return;
    }
    if (writesLeft case final int left) writesLeft = left - 1;
    final (void Function() apply, Completer<void> done) = _waiting.removeLast();
    apply();
    done.complete();
  }

  void restart() {
    _waiting.clear();
    refused = null;
    writesLeft = null;
    powerCut = Completer<void>();
  }
}

class _Keychain extends Fake implements FlutterSecureStorage {
  _Keychain(this.disk);

  final _Disk disk;
  final Map<String, String> records = <String, String>{};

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
      records[key];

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
  }) =>
      disk.write(key, () => records[key] = value!);

  @override
  Future<void> delete({
    required String key,
    AppleOptions? iOptions,
    AndroidOptions? aOptions,
    LinuxOptions? lOptions,
    WebOptions? webOptions,
    AppleOptions? mOptions,
    WindowsOptions? wOptions,
  }) =>
      disk.write(key, () => records.remove(key));
}

final class _Preferences extends InMemorySharedPreferencesAsync {
  _Preferences(this.disk) : super.empty();

  final _Disk disk;

  @override
  Future<bool> setString(
      String key, String value, SharedPreferencesOptions options) async {
    await disk.write(
        key, () => unawaited(super.setString(key, value, options)));
    return true;
  }

  @override
  Future<bool> setStringList(
      String key, List<String> value, SharedPreferencesOptions options) async {
    await disk.write(
        key, () => unawaited(super.setStringList(key, value, options)));
    return true;
  }
}

class _Switch extends Fake implements PreparedIdentitySwitch {
  @override
  Future<void> commit() async {}
}

class _Telepathy extends Fake implements Telepathy {
  @override
  Future<PreparedIdentitySwitch> prepareIdentitySwitch(
          {required List<int> targetKey,
          required List<Contact> targetContacts,
          required List<String> targetBlocked}) async =>
      _Switch();

  @override
  void updateContact({required Contact contact}) {}
}

/// What is left when the power goes between any two writes of a change to the
/// profiles.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(initNativeRustLib);
  tearDownAll(RustLib.dispose);

  late _Disk disk;
  late _Keychain keychain;
  late SharedPreferencesAsync options;

  void useEmptyStores() {
    disk = _Disk();
    keychain = _Keychain(disk);
    SharedPreferencesAsyncPlatform.instance = _Preferences(disk);
    options = SharedPreferencesAsync();
  }

  setUp(useEmptyStores);
  tearDown(() => SharedPreferencesAsyncPlatform.instance = null);

  Future<ProfilesController> start() async {
    disk.restart();
    final ProfilesController controller =
        ProfilesController(storage: keychain, options: options);
    await controller.init(const <String>[]);
    expect(disk.idle, isTrue, reason: 'startup waits for its own writes');
    return controller;
  }

  /// Two profiles with a contact each, and 'home' in use.
  Future<ProfilesController> startWithTwoProfiles() async {
    useEmptyStores();
    for (final (String id, int key) in <(String, int)>[
      ('home', 1),
      ('work', 2),
    ]) {
      keychain.records.addAll(<String, String>{
        '$id-keypair': base64Encode(List<int>.filled(32, key)),
        '$id-peerId': 'as an older version wrote it',
        '$id-nickname': 'Zoë at $id',
        '$id-contacts': jsonEncode(<String, Object?>{
          'ada': <String, Object?>{
            'nickname': 'Ada Lovelace',
            'peerId': generateKeys().$1,
          },
        }),
        '$id-rooms': '{}',
      });
    }
    await options.setStringList('profilesV2', <String>['home', 'work']);
    await options.setString('activeProfile', 'home');
    return start();
  }

  /// Runs [change] on what [begin] gives, with the power going after each
  /// number of writes in turn, and calls [check] after every restart with
  /// whether the change had been reported as done.
  Future<void> cutAfterEveryWrite({
    required Future<ProfilesController> Function() begin,
    required Future<void> Function(ProfilesController controller) change,
    required Future<void> Function(ProfilesController restarted, bool done)
        check,
  }) async {
    bool done = false;
    for (int writes = 0; !done; writes++) {
      final ProfilesController controller = await begin();
      disk.writesLeft = writes;
      await Future.any(<Future<void>>[
        change(controller).then((_) => done = true),
        disk.powerCut.future,
      ]);
      await check(await start(), done);
      expect(writes, lessThan(50), reason: 'the change never ends');
    }
  }

  for (final (String description, String deleted, String kept)
      in <(String, String, String)>[
    ('another profile', 'work', 'home'),
    ('the profile in use', 'home', 'work'),
  ]) {
    test('$description is deleted as a whole or not at all', () async {
      await cutAfterEveryWrite(
        begin: startWithTwoProfiles,
        change: (ProfilesController controller) =>
            controller.removeProfile(deleted, telepathy: _Telepathy()),
        check: (ProfilesController restarted, bool done) async {
          final bool stays = restarted.profiles.containsKey(deleted);
          if (done) expect(stays, isFalse);
          expect(restarted.profiles.keys,
              stays ? <String>['home', 'work'] : <String>[kept]);
          expect(restarted.hasActiveProfile, isTrue);
          for (final Profile(:String nickname, :Map<String, Contact> contacts)
              in restarted.profiles.values) {
            expect(nickname, startsWith('Zoë at '));
            expect(contacts.values.single.nickname(), 'Ada Lovelace');
          }
          if (!stays) {
            expect(
                keychain.records.keys
                    .where((String key) => key.startsWith(deleted)),
                isEmpty,
                reason: 'the key and the contacts are gone with the profile');
          }
          expect(
              await options.getStringList('profileDeletionTombstones'), isEmpty,
              reason: 'nothing is left to clean up');
        },
      );
    });
  }

  test('a new profile is there as a whole or not at all', () async {
    await cutAfterEveryWrite(
      begin: startWithTwoProfiles,
      change: (ProfilesController controller) async =>
          await controller.createProfile('On the road'),
      check: (ProfilesController restarted, bool done) async {
        final List<String> names = <String>[
          for (final Profile profile in restarted.profiles.values)
            profile.nickname
        ];
        expect(names, <String>[
          'Zoë at home',
          'Zoë at work',
          if (done || names.length == 3) 'On the road',
        ]);
        expect(restarted.activeProfile, 'home');
      },
    );
  });

  test('a new profile that could not be listed leaves nothing behind',
      () async {
    await cutAfterEveryWrite(
      begin: startWithTwoProfiles,
      change: (ProfilesController controller) async {
        disk.refused = 'profilesV2';
        // expectLater would keep the test open after a power cut.
        Object? failure;
        try {
          await controller.createProfile('On the road');
        } catch (error) {
          failure = error;
        }
        expect(failure, isStateError);
        expect(controller.profiles, hasLength(2));
        expect(
            await options.getStringList('profileDeletionTombstones'), isEmpty,
            reason: 'the cleanup is complete');
      },
      check: (ProfilesController restarted, bool done) async {
        expect(restarted.profiles.keys, <String>['home', 'work']);
        expect(
            await options.getStringList('profileDeletionTombstones'), isEmpty);
        if (done) {
          expect(
              keychain.records.keys.where((String key) =>
                  !key.startsWith('home-') && !key.startsWith('work-')),
              isEmpty);
        }
      },
    );
  });

  test('the first start leaves one profile, however often it is cut short',
      () async {
    await cutAfterEveryWrite(
      begin: () async {
        useEmptyStores();
        return ProfilesController(storage: keychain, options: options);
      },
      change: (ProfilesController controller) =>
          controller.init(const <String>[]),
      check: (ProfilesController restarted, bool done) async {
        expect(restarted.profiles.values.single.nickname, 'Default');
        final String id = restarted.activeProfile;
        expect(await options.getString('activeProfile'), id);
        expect((await start()).activeProfile, id);
      },
    );
  });

  test('a change to the rooms or contacts is on the disk once it is saved',
      () async {
    final ProfilesController controller = await startWithTwoProfiles();

    controller.contacts.values.single.setNickname(nickname: 'Ada, Countess');
    await controller.saveContact(controller.contacts.values.single,
        telepathy: _Telepathy());
    controller.addRoom(
        'Friday Retro', <String>[generateKeys().$1, controller.peerId]);
    await controller.saveRooms();
    disk.writesLeft = 0;

    final ProfilesController restarted = await start();
    expect(restarted.contacts.values.single.nickname(), 'Ada, Countess');
    expect(restarted.rooms.values.single.nickname, 'Friday Retro');
  });
}
