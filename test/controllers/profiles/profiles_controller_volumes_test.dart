import 'dart:convert';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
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

  // Identity keys come from the Rust core.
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
      'the volume of a room member outlives a restart and reaches the backend before the room',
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

    final ProfilesController restarted = await restartedProfiles();
    expect(restarted.volumeOf(friend), 3);
    expect(restarted.volumeOf(stranger), -9);
    expect(restarted.volumeOf(unheard), 0);

    telepathy.memberVolumes.clear();
    final Room room = restarted.addRoom('Friday Retro',
        <String>[restarted.peerId, friend, base32Of(stranger), unheard]);
    restarted.applyMemberVolumes(room, telepathy: telepathy);
    expect(telepathy.memberVolumes,
        <(String, double)>[(stranger, -9), (unheard, 0)],
        reason: 'the backend has the volumes of contacts already');
  });

  test('the volume of a room member goes to the contact they become', () async {
    final fixture = await profilesFixture();
    final ProfilesController controller = fixture.controller;
    final String stranger = generateKeys().$1;
    controller.setVolumeOf(stranger, -9, telepathy: fixture.telepathy);
    await controller.saveVolumeOf(stranger, telepathy: fixture.telepathy);

    final Contact contact = controller.addContact('Tomás Ortega', stranger,
        telepathy: fixture.telepathy);
    await controller.settled();

    expect(contact.outputVolume(), -9);
    final ProfilesController restarted = await restartedProfiles();
    expect(restarted.volumeOf(stranger), -9);
    expect(restarted.currentProfile.memberVolumes, isEmpty);
  });

  test('a stored volume is ignored when it is none', () async {
    final fixture = await profilesFixture();
    await fixture.storage.write(
        key: 'alpha-memberVolumes',
        value: jsonEncode(<String, Object?>{
          'loud': 400,
          'text': 'full',
          'missing': null,
          'quiet': -4.5,
        }));

    final ProfilesController restarted = await restartedProfiles();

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
}
