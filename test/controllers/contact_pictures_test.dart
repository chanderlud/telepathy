import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/profiles_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/contact_picture.dart';

import '../support/fake_contact.dart';
import '../support/test_pictures.dart';

const String _ada = 'ada-profile';
const String _grace = 'grace-profile';

/// Saved contact records the way the app writes them, nicknames with
/// non-ASCII text included.
final Map<String, Object> _adaContacts = <String, Object>{
  'c-babbage': <String, Object>{
    'nickname': 'Charles Babbage',
    'peerId': 'peer-babbage',
    'outputVolume': 0.0,
  },
  'c-menabrea': <String, Object>{
    'nickname': 'Luigi Menabrea 🇮🇹',
    'peerId': 'peer-menabrea',
    'outputVolume': -3.5,
  },
};

String _pictureKey(String profile, String contact) =>
    '$profile-contact-picture-$contact';

/// Builds contacts from saved records without the native library. The
/// bridge is replaced because widget tests cannot load it; the controller
/// code under test is real.
class _ContactsApi implements RustLibApi {
  @override
  Contact crateTypesContactFromParts(
          {required String id,
          required String nickname,
          required String peerId,
          required double outputVolume}) =>
      FakeContact(id: id, contactNickname: nickname);

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// The backend is not reached when an inactive profile is removed.
class _UnusedTelepathy implements Telepathy {
  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// Secure storage whose writes to picture records fail, like a keychain
/// that refuses an item.
class _PictureWriteFailingStorage extends FlutterSecureStorage {
  const _PictureWriteFailingStorage();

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
  }) {
    if (key.contains('-contact-picture-')) {
      throw StateError('keychain refused the item');
    }
    return super.write(key: key, value: value);
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Uint8List portrait;
  late Uint8List otherPortrait;

  setUpAll(() async {
    RustLib.initMock(api: _ContactsApi());
    portrait = await prepareContactPicture(await centredSubjectPng(900, 1200));
    otherPortrait =
        await prepareContactPicture(await centredSubjectPng(64, 64));
  });

  tearDownAll(RustLib.dispose);

  setUp(() async {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    const FlutterSecureStorage storage = FlutterSecureStorage();
    for (final String id in <String>[_ada, _grace]) {
      await storage.write(
          key: '$id-keypair', value: base64Encode(List<int>.filled(32, 7)));
      await storage.write(key: '$id-peerId', value: '$id-peer');
      await storage.write(key: '$id-nickname', value: id);
      await storage.write(key: '$id-rooms', value: '{}');
    }
    await storage.write(key: '$_ada-contacts', value: jsonEncode(_adaContacts));
    await storage.write(
      key: '$_grace-contacts',
      value: jsonEncode(<String, Object>{
        'c-hopper': <String, Object>{
          'nickname': 'Grace Hopper',
          'peerId': 'peer-hopper',
          'outputVolume': 0.0,
        },
      }),
    );
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    await options.setStringList('profilesV2', const <String>[_ada, _grace]);
    await options.setString('activeProfile', _ada);
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  Future<ProfilesController> start(
      [FlutterSecureStorage storage = const FlutterSecureStorage()]) async {
    final ProfilesController controller = ProfilesController(
      storage: storage,
      options: SharedPreferencesAsync(),
      roomHasher: ({required List<String> peers}) => peers.join('|'),
    );
    await controller.init(const <String>[]);
    return controller;
  }

  test('a chosen picture is saved on its own and is back after a restart',
      () async {
    final ProfilesController controller = await start();
    final Contact babbage = controller.contacts['c-babbage']!;
    int notifications = 0;
    controller.addListener(() => notifications++);

    await controller.setContactPicture(babbage, portrait);

    expect(notifications, 1);
    const FlutterSecureStorage storage = FlutterSecureStorage();
    expect(await storage.read(key: _pictureKey(_ada, 'c-babbage')),
        base64Encode(portrait));
    // Saving names and volumes never carries picture data.
    await controller.saveContacts();
    expect(await storage.read(key: '$_ada-contacts'),
        isNot(contains(base64Encode(portrait))));

    final ProfilesController restarted = await start();
    expect(restarted.contactPicture('c-babbage'), portrait);
    expect(restarted.contactPicture('c-menabrea'), isNull);
    expect(restarted.contacts['c-menabrea']!.nickname(), 'Luigi Menabrea 🇮🇹');
  });

  test('a picture belongs to its profile', () async {
    final ProfilesController controller = await start();
    await controller.setContactPicture(
        controller.contacts['c-babbage']!, portrait);

    expect(controller.profiles[_grace]!.contactPictures, isEmpty);
    expect(controller.contactPicture('c-hopper'), isNull);
  });

  test('removing a picture deletes its record and survives a restart',
      () async {
    final ProfilesController controller = await start();
    final Contact babbage = controller.contacts['c-babbage']!;
    await controller.setContactPicture(babbage, portrait);
    await controller.setContactPicture(babbage, otherPortrait);
    expect(controller.contactPicture('c-babbage'), otherPortrait);

    await controller.setContactPicture(babbage, null);

    expect(controller.contactPicture('c-babbage'), isNull);
    expect(
        await const FlutterSecureStorage()
            .read(key: _pictureKey(_ada, 'c-babbage')),
        isNull);
    expect((await start()).contactPicture('c-babbage'), isNull);
  });

  test('deleting a contact deletes its picture', () async {
    final ProfilesController controller = await start();
    final Contact babbage = controller.contacts['c-babbage']!;
    await controller.setContactPicture(babbage, portrait);

    controller.removeContact(babbage);
    // Saves run in order, so this one finishes after the deletions.
    await controller.saveContacts();

    expect(controller.contactPicture('c-babbage'), isNull);
    expect(
        await const FlutterSecureStorage()
            .read(key: _pictureKey(_ada, 'c-babbage')),
        isNull);
  });

  test('a picture finished after its contact was deleted is dropped', () async {
    final ProfilesController controller = await start();
    final Contact babbage = controller.contacts['c-babbage']!;
    controller.removeContact(babbage);

    await controller.setContactPicture(babbage, portrait);

    expect(controller.contactPicture('c-babbage'), isNull);
    expect(
        await const FlutterSecureStorage()
            .read(key: _pictureKey(_ada, 'c-babbage')),
        isNull);
  });

  test('an unreadable saved picture is skipped and its contact still loads',
      () async {
    const FlutterSecureStorage storage = FlutterSecureStorage();
    await storage.write(
        key: _pictureKey(_ada, 'c-babbage'), value: 'not base64 at all ✗');
    await storage.write(
        key: _pictureKey(_ada, 'c-menabrea'), value: base64Encode(portrait));

    final ProfilesController controller = await start();

    expect(controller.contacts.keys, containsAll(<String>['c-babbage']));
    expect(controller.contactPicture('c-babbage'), isNull);
    expect(controller.contactPicture('c-menabrea'), portrait);
  });

  test('a failed save brings back the previous picture and reports it',
      () async {
    const FlutterSecureStorage working = FlutterSecureStorage();
    await working.write(
        key: _pictureKey(_ada, 'c-babbage'), value: base64Encode(portrait));
    final ProfilesController controller =
        await start(const _PictureWriteFailingStorage());
    final Contact babbage = controller.contacts['c-babbage']!;
    expect(controller.contactPicture('c-babbage'), portrait);

    await expectLater(controller.setContactPicture(babbage, otherPortrait),
        throwsA(isA<StateError>()));

    expect(controller.contactPicture('c-babbage'), portrait);
    expect(await working.read(key: _pictureKey(_ada, 'c-babbage')),
        base64Encode(portrait));
  });

  test('deleting a profile deletes its pictures and no other profile\'s',
      () async {
    const FlutterSecureStorage storage = FlutterSecureStorage();
    await storage.write(
        key: _pictureKey(_grace, 'c-hopper'), value: base64Encode(portrait));
    // A picture left behind by a contact whose deletion never finished.
    await storage.write(
        key: _pictureKey(_grace, 'c-gone'), value: base64Encode(portrait));
    final ProfilesController controller = await start();
    await controller.setContactPicture(
        controller.contacts['c-babbage']!, otherPortrait);

    await controller.removeProfile(_grace, telepathy: _UnusedTelepathy());

    final Map<String, String> left = await storage.readAll();
    expect(left.keys.where((String key) => key.startsWith(_grace)), isEmpty);
    expect(left[_pictureKey(_ada, 'c-babbage')], base64Encode(otherPortrait));
  });
}
