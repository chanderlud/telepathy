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
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/models/index.dart';

import '../../support/native_rust_lib.dart';

const FlutterSecureStorage _storage = FlutterSecureStorage();

class _Telepathy extends Fake implements Telepathy {
  final List<String> updated = <String>[];

  @override
  void updateContact({required Contact contact}) =>
      updated.add(contact.nickname());
}

/// Stores a profile the way the app does, with [contacts] and [rooms] as the
/// text of their records.
Future<void> _saveProfile(
  String id, {
  String? nickname,
  int key = 1,
  String? contacts,
  String? rooms,
}) async {
  await _storage.write(
      key: '$id-keypair', value: base64Encode(List<int>.filled(32, key)));
  if (nickname != null) {
    await _storage.write(key: '$id-nickname', value: nickname);
  }
  if (contacts != null) {
    await _storage.write(key: '$id-contacts', value: contacts);
  }
  if (rooms != null) await _storage.write(key: '$id-rooms', value: rooms);
}

Future<ProfilesController> _start(
    [List<String> arguments = const <String>[]]) async {
  final ProfilesController controller =
      ProfilesController(storage: _storage, options: SharedPreferencesAsync());
  await controller.init(arguments);
  addTearDown(controller.dispose);
  return controller;
}

bool _warned(String about) => console.logs
    .any((Log log) => log.type == 'warning' && log.message.contains(about));

/// The warning about a record that was left out, which starts with [start].
String _warning(String start) => console.logs
    .singleWhere(
        (Log log) => log.type == 'warning' && log.message.startsWith(start))
    .message;

/// What an earlier version, a damaged disk or another program can have left
/// in storage, and what the profile list does with it.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(initNativeRustLib);
  tearDownAll(RustLib.dispose);

  late SharedPreferencesAsync options;

  setUp(() {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    options = SharedPreferencesAsync();
    console.logs.clear();
  });
  tearDown(() => SharedPreferencesAsyncPlatform.instance = null);

  group('at startup', () {
    setUp(() async {
      await _saveProfile('home', nickname: 'Zoë at home', key: 1);
      await _saveProfile('work', nickname: 'Zoë at work', key: 2);
      await _saveProfile('travel', nickname: 'On the road', key: 3);
      await options
          .setStringList('profilesV2', <String>['home', 'work', 'travel']);
    });

    test('the profile used last is opened, and the first when it is gone',
        () async {
      await options.setString('activeProfile', 'work');
      expect((await _start()).activeProfile, 'work');

      await options.setString('activeProfile', 'deleted-long-ago');
      final ProfilesController controller = await _start();
      expect(controller.activeProfile, 'home');
      expect(await options.getString('activeProfile'), 'home',
          reason: 'the choice is stored for the next start');

      await options.remove('activeProfile');
      expect((await _start()).activeProfile, 'home');
    });

    test('a profile named on the command line is opened, by id or by name',
        () async {
      await options.setString('activeProfile', 'work');

      expect((await _start(<String>['travel'])).activeProfile, 'travel');
      expect(await options.getString('activeProfile'), 'travel');
      expect((await _start(<String>['Zoë at home'])).activeProfile, 'home');

      // Only the first argument names a profile.
      expect((await _start(<String>['work', 'travel'])).activeProfile, 'work');
    });

    test('of two profiles with one name, the first is opened', () async {
      await _saveProfile('travel', nickname: 'Zoë at work', key: 3);

      expect((await _start(<String>['Zoë at work'])).activeProfile, 'work');
    });

    test('a name on the command line that fits no profile changes nothing',
        () async {
      await options.setString('activeProfile', 'work');

      expect((await _start(<String>['zoë at home'])).activeProfile, 'work',
          reason: 'names are matched exactly');
      expect(_warned('Profile override not found: zoë at home'), isTrue);

      console.logs.clear();
      expect((await _start(<String>['  '])).activeProfile, 'work');
      expect((await _start(<String>[''])).activeProfile, 'work');
      expect(_warned('Profile override not found'), isFalse,
          reason: 'a blank argument names nothing');
    });

    test('an id listed twice or blank is opened once', () async {
      await options.setStringList(
          'profilesV2', <String>['home', ' home ', '', '  ', 'work', 'home']);

      final ProfilesController controller = await _start();

      expect(controller.profiles.keys, <String>['home', 'work']);
    });

    test('a profile without a name is called Unnamed Profile', () async {
      await _saveProfile('nameless', key: 4);
      await _saveProfile('blank', nickname: '   ', key: 5);
      await options.setStringList('profilesV2', <String>['nameless', 'blank']);

      final ProfilesController controller = await _start();

      expect(controller.profiles['nameless']?.nickname, 'Unnamed Profile');
      expect(controller.profiles['blank']?.nickname, 'Unnamed Profile');
    });

    test('loading is announced once it is complete', () async {
      final ProfilesController controller =
          ProfilesController(storage: _storage, options: options);
      addTearDown(controller.dispose);
      final List<bool> initialized = <bool>[];
      controller.addListener(() => initialized.add(controller.isInitialized));

      await controller.init(const <String>[]);

      expect(initialized, <bool>[true]);
      expect(controller.hasActiveProfile, isTrue);
    });
  });

  group('stored contacts', () {
    late List<String> peers;

    setUp(() async {
      peers = <String>[for (int i = 0; i < 6; i++) generateKeys().$1];
      await options.setStringList('profilesV2', <String>['home']);
    });

    test('that are damaged are left out, and the others are kept', () async {
      await _saveProfile('home',
          nickname: 'Zoë at home',
          contacts: jsonEncode(<String, Object?>{
            'good': {
              'nickname': 'Łukasz',
              'peerId': peers[0],
              'outputVolume': 7.5
            },
            'whole-number': {
              'nickname': 'Noor',
              'peerId': peers[1],
              'outputVolume': -4
            },
            'no-volume': {'nickname': 'Mei', 'peerId': peers[2]},
            'not-a-record': 'Łukasz',
            'a-list': <String>['Łukasz', peers[3]],
            'no-name': {'peerId': peers[3]},
            'no-peer': {'nickname': 'Ghost'},
            'number-name': {'nickname': 7, 'peerId': peers[3]},
            'number-peer': {'nickname': 'Seven', 'peerId': 7},
            'bad-peer': {'nickname': 'Mallory', 'peerId': 'not a peer id'},
          }));

      final ProfilesController controller = await _start();

      expect(controller.contacts.keys,
          <String>['good', 'whole-number', 'no-volume']);
      expect(controller.contacts['good']!.nickname(), 'Łukasz');
      expect(controller.contacts['good']!.peerId(), peers[0]);
      expect(controller.contacts['good']!.outputVolume(), 7.5);
      expect(controller.contacts['whole-number']!.outputVolume(), -4);
      expect(controller.contacts['no-volume']!.outputVolume(), 0);
      expect(controller.contactWithPeerId(peers[1])?.nickname(), 'Noor');
      expect(controller.contactWithPeerId(peers[3]), isNull);
      expect(controller.getContact('good'), isNotNull);
      expect(controller.getContact('bad-peer'), isNull);

      final String warning =
          _warning('invalid contact "Mallory" (bad-peer) in home-contacts: ');
      expect(warning, isNot(contains('Instance of')));
      expect(warning.split('home-contacts: ').last, isNotEmpty);
    });

    test('keep a volume inside the range, and lose one outside it', () async {
      final Map<String, Object?> volumes = <String, Object?>{
        'lowest': -15,
        'highest': 15.0,
        'too-low': -15.01,
        'too-high': 15.5,
        'text': 'loud',
        'nothing': null,
      };
      await _saveProfile('home',
          contacts: jsonEncode(<String, Object?>{
            for (final (int i, MapEntry<String, Object?> entry)
                in volumes.entries.indexed)
              entry.key: {
                'nickname': entry.key,
                'peerId': peers[i],
                'outputVolume': entry.value,
              },
          }));

      final ProfilesController controller = await _start();

      expect(<String, double>{
        for (final MapEntry<String, Contact> entry
            in controller.contacts.entries)
          entry.key: entry.value.outputVolume(),
      }, <String, double>{
        'lowest': -15,
        'highest': 15,
        'too-low': 0,
        'too-high': 0,
        'text': 0,
        'nothing': 0,
      });
      expect(_warned('invalid outputVolume for too-high'), isTrue);
      expect(_warned('invalid outputVolume for lowest'), isFalse);
    });

    test('that are not a JSON object mean no contacts', () async {
      for (final String damaged in <String>[
        'not json',
        '["Łukasz"]',
        '"Łukasz"',
        '{"good": ',
        '   ',
        '',
      ]) {
        await _saveProfile('home', nickname: 'Zoë at home', contacts: damaged);

        final ProfilesController controller = await _start();

        expect(controller.contacts, isEmpty, reason: damaged);
        expect(controller.currentProfile.nickname, 'Zoë at home',
            reason: 'the profile itself still loads');
      }
    });
  });

  group('stored rooms', () {
    late List<String> members;

    setUp(() async {
      members = <String>[generateKeys().$1, generateKeys().$1];
      await options.setStringList('profilesV2', <String>['home']);
    });

    test('that are damaged are left out, and the others are kept', () async {
      await _saveProfile('home',
          rooms: jsonEncode(<String, Object?>{
            'town-hall': {'nickname': 'Town hall · 市役所', 'peerIds': members},
            'not-a-record': 'Town hall',
            'no-members': {'nickname': 'Empty'},
            'members-as-text': {'nickname': 'Text', 'peerIds': members.first},
            'number-member': {
              'nickname': 'Numbers',
              'peerIds': <Object>[members.first, 7]
            },
            'number-name': {'nickname': 7, 'peerIds': members},
            'no-name': {'peerIds': members},
          }));

      final ProfilesController controller = await _start();

      expect(controller.rooms.keys, <String>['town-hall']);
      final Room room = controller.rooms['town-hall']!;
      expect(room.nickname, 'Town hall · 市役所');
      expect(room.peerIds, members);
      expect(room.id, roomHash(peers: members));
    });

    test('with a member ID the backend cannot read cost only that room',
        () async {
      final String friend = generateKeys().$1;
      await _saveProfile('home',
          contacts: jsonEncode(<String, Object?>{
            'friend': {'nickname': 'Friend', 'peerId': friend},
          }),
          rooms: jsonEncode(<String, Object?>{
            'before': {'nickname': 'Before', 'peerIds': members},
            'unreadable': {
              'nickname': 'Unreadable',
              'peerIds': <String>[members.first, 'not a peer id']
            },
            'after': {
              'nickname': 'After',
              'peerIds': members.reversed.toList()
            },
          }));

      final ProfilesController controller = await _start();

      expect(controller.rooms.keys, <String>['before', 'after']);
      expect(controller.contacts.values.single.nickname(), 'Friend');
      expect(
          _warning('invalid room'),
          'invalid room "Unreadable" (unreadable) in home-rooms: '
          'cannot read the member ID "not a peer id"');
    });

    test('that are not a JSON object mean no rooms', () async {
      for (final String damaged in <String>['not json', '[]', '7', '  ']) {
        await _saveProfile('home', rooms: damaged);

        expect((await _start()).rooms, isEmpty, reason: damaged);
      }
    });

    test('kept under another key can still be removed', () async {
      await _saveProfile('home',
          rooms: jsonEncode(<String, Object?>{
            'town-hall': {'nickname': 'Town hall', 'peerIds': members},
          }));
      final ProfilesController controller = await _start();
      final Room room = controller.rooms.values.single;
      expect(controller.rooms.containsKey(room.id), isFalse);
      int notifications = 0;
      controller.addListener(() => notifications++);

      controller.removeRoom(
          Room(id: 'some-other-room', peerIds: members, nickname: 'Other'));
      expect(controller.rooms, hasLength(1));
      expect(notifications, 0, reason: 'nothing was removed');

      controller.removeRoom(room);
      expect(controller.rooms, isEmpty);
      expect(notifications, 1);
      await controller.saveRooms();
      expect(await _storage.read(key: 'home-rooms'), '{}');
    });
  });

  group('a change', () {
    late ProfilesController controller;
    late _Telepathy telepathy;
    late int notifications;

    setUp(() async {
      controller = await _start();
      telepathy = _Telepathy();
      notifications = 0;
      controller.addListener(() => notifications++);
    });

    /// What is stored for the active profile under [name], once the pending
    /// saves are through.
    Future<Map<String, dynamic>> stored(String name) async {
      await controller.saveRooms();
      return jsonDecode(
              (await _storage.read(key: '${controller.activeProfile}-$name'))!)
          as Map<String, dynamic>;
    }

    test('to the list of rooms or contacts is saved by itself', () async {
      Future<Object?> onDisk(String name) async {
        await pumpEventQueue();
        final String? text =
            await _storage.read(key: '${controller.activeProfile}-$name');
        return (jsonDecode(text!) as Map<String, dynamic>).keys.toList();
      }

      final Room room = controller.addRoom(
          'Friday Retro', <String>[generateKeys().$1, controller.peerId]);
      expect(await onDisk('rooms'), <String>[room.id]);
      controller.removeRoom(room);
      expect(await onDisk('rooms'), isEmpty);

      final Contact contact = controller
          .addContact('Zoë Müller', generateKeys().$1, telepathy: telepathy);
      expect(await onDisk('contacts'), <String>[contact.id()]);
      controller.removeContact(contact);
      expect(await onDisk('contacts'), isEmpty);
    });

    test('to the rooms is announced and saved', () async {
      final List<String> members = <String>[
        generateKeys().$1,
        controller.peerId
      ];

      final Room room = controller.addRoom('Friday Retro', members);
      expect(notifications, 1);
      expect(room.id, controller.hashRoomPeers(members));
      expect(controller.rooms[room.id], same(room));
      members.add('changed-after-the-call');
      expect(room.peerIds, hasLength(2),
          reason: 'the room keeps its own list of members');
      notifications = 0;
      expect((await stored('rooms')).keys, <String>[room.id]);

      room.nickname = 'Friday Retro · Q4';
      notifications = 0;
      await controller.saveRooms();
      expect(notifications, 1);
      expect((await stored('rooms'))[room.id]['nickname'], 'Friday Retro · Q4');

      notifications = 0;
      controller.removeRoom(room);
      expect(notifications, 1);
      expect(await stored('rooms'), isEmpty);
    });

    test('to the contacts is announced, saved and given to the backend',
        () async {
      final String peer = generateKeys().$1;

      final Contact contact =
          controller.addContact('Łukasz', peer, telepathy: telepathy);
      expect(notifications, 1);
      expect(controller.contacts[contact.id()], same(contact));
      expect((await stored('contacts'))[contact.id()], <String, dynamic>{
        'nickname': 'Łukasz',
        'peerId': peer,
        'outputVolume': 0.0,
      });
      expect(telepathy.updated, <String>['Łukasz']);

      notifications = 0;
      controller.removeContact(contact);
      expect(notifications, 1);
      expect(await stored('contacts'), isEmpty);
      notifications = 0;
      controller.removeContact(contact);
      expect(notifications, 0, reason: 'the contact was already gone');
    });

    test('that cannot be made is refused without a trace', () async {
      expect(
          () => controller.addContact('Mallory', 'not a peer id',
              telepathy: telepathy),
          throwsA(isA<DartError>()));
      expect(controller.contacts, isEmpty);
      expect(telepathy.updated, isEmpty);

      final ProfilesController refusing = ProfilesController(
        storage: _storage,
        options: options,
        roomHasher: ({required List<String> peers}) =>
            throw const DartError(message: 'not a peer id'),
      );
      await refusing.init(const <String>[]);
      addTearDown(refusing.dispose);
      int announced = 0;
      refusing.addListener(() => announced++);

      expect(refusing.tryAddRoom('Broken', <String>['not a peer id']), isNull);
      expect(refusing.rooms, isEmpty);
      expect(announced, 0);
    });

    test('of profile without a name gets one, and is announced', () async {
      final String blank = await controller.createProfile('   ');
      expect(controller.profiles[blank]?.nickname, 'Unnamed Profile');
      expect(notifications, 1);

      final String padded = await controller.createProfile(' Zoë ');
      expect(controller.profiles[padded]?.nickname, ' Zoë ',
          reason: 'a name is kept as typed');
      expect(notifications, 2);
      expect(await options.getStringList('profilesV2'),
          containsAll(<String>[blank, padded]));
    });
  });
}
