import 'dart:async';
import 'dart:convert';
import 'dart:math' show min;

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/core/rust/flutter/peer_ids.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';

import '../../support/native_rust_lib.dart';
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

  test('the backend gets every contact as it was last saved', () async {
    final fixture = await profilesFixture();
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
    final fixture = await profilesFixture();
    final (String peerId, _) = generateKeys();

    final Contact contact = fixture.controller
        .addContact('Tomás Ortega', peerId, telepathy: fixture.telepathy);
    fixture.controller.removeContact(contact);
    await fixture.controller.saveRooms();

    expect(fixture.telepathy.updated, isEmpty);
  });

  test('contacts saved during a profile switch stay with their profile',
      () async {
    final fixture = await profilesFixture();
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

  Future<ProfilesController> reload() async {
    final ProfilesController controller = ProfilesController(
      storage: const FlutterSecureStorage(),
      options: SharedPreferencesAsync(),
      roomHasher: joinedRoomHash,
    );
    await controller.init(const <String>[]);
    return controller;
  }

  group('the volume of a room member', () {
    test('outlives a restart and reaches the backend before the room',
        () async {
      final fixture = await profilesFixture();
      final ProfilesController controller = fixture.controller;
      final ScriptedTelepathy telepathy = fixture.telepathy;
      final String friend = generateKeys().$1;
      final String stranger = generateKeys().$1;
      final String unheard = generateKeys().$1;
      controller.addContact('Zoë Okafor-Ståhl', friend, telepathy: telepathy);
      int changes = 0;
      controller.volumeChanges.addListener(() => changes++);

      controller.setVolumeOf(friend, 3, telepathy: telepathy);
      controller.setVolumeOf(stranger, -9, telepathy: telepathy);
      expect(changes, 2);
      expect(telepathy.contactVolumes, <(String, double)>[(friend, 3)]);
      expect(telepathy.memberVolumes, <(String, double)>[(stranger, -9)]);
      await controller.saveVolumeOf(friend, telepathy: telepathy);
      await controller.saveVolumeOf(stranger, telepathy: telepathy);

      final ProfilesController restarted = await reload();
      expect(restarted.volumeOf(friend), 3);
      expect(restarted.volumeOf(stranger), -9);
      expect(restarted.volumeOf(unheard), 0);

      telepathy.memberVolumes.clear();
      final Room room = restarted.addRoom('Friday Retro',
          <String>[restarted.peerId, friend, _base32(stranger), unheard]);
      restarted.applyMemberVolumes(room, telepathy: telepathy);
      expect(telepathy.memberVolumes,
          <(String, double)>[(stranger, -9), (unheard, 0)],
          reason: 'the backend has the volumes of contacts already');
    });

    test('goes to the contact they become', () async {
      final fixture = await profilesFixture();
      final ProfilesController controller = fixture.controller;
      final String stranger = generateKeys().$1;
      controller.setVolumeOf(stranger, -9, telepathy: fixture.telepathy);
      await controller.saveVolumeOf(stranger, telepathy: fixture.telepathy);

      final Contact contact = controller.addContact('Tomás Ortega', stranger,
          telepathy: fixture.telepathy);
      await controller.settled();

      expect(contact.outputVolume(), -9);
      final ProfilesController restarted = await reload();
      expect(restarted.volumeOf(stranger), -9);
      expect(restarted.currentProfile.memberVolumes, isEmpty);
    });

    test('is ignored when what was stored is no volume', () async {
      final fixture = await profilesFixture();
      await fixture.storage.write(
          key: 'alpha-memberVolumes',
          value: jsonEncode(<String, Object?>{
            'loud': 400,
            'text': 'full',
            'missing': null,
            'quiet': -4.5,
          }));

      final ProfilesController restarted = await reload();

      expect(<double>[
        for (final String id in <String>['loud', 'text', 'missing', 'quiet'])
          restarted.volumeOf(id),
      ], <double>[
        0,
        0,
        0,
        -4.5
      ]);
    });
  });

  group('blocked peers', () {
    test('a block outlives a restart and stays with its profile', () async {
      final fixture = await profilesFixture();
      final ProfilesController controller = fixture.controller;
      final ScriptedTelepathy telepathy = fixture.telepathy;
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
      final fixture = await profilesFixture();
      final String peerId = generateKeys().$1;
      final String base32 = _base32(peerId);
      expect(fixture.controller.isValidPeerId(base32), isTrue);

      await fixture.controller.blockPeer(base32, telepathy: fixture.telepathy);

      expect(fixture.controller.blocked.keys, <String>[peerId]);
      expect(
          fixture.controller.blockedAmong(<String>[base32]), <String>[peerId]);
    });

    test('a contact that is also blocked is not loaded', () async {
      final fixture = await profilesFixture();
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
      final fixture = await profilesFixture();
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
      final fixture = await profilesFixture();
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
      final fixture = await profilesFixture();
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
      final fixture = await profilesFixture();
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
      final fixture = await profilesFixture(storage: storage);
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
      final fixture = await profilesFixture(storage: storage);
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
