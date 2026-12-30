import 'dart:convert';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';

import 'recording_telepathy.dart';

class FakePreparedIdentitySwitch implements PreparedIdentitySwitch {
  FakePreparedIdentitySwitch(this.onCommit);

  final void Function() onCommit;

  @override
  Future<void> commit() async => onCommit();

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class PendingIdentitySwitchFixture {
  const PendingIdentitySwitchFixture({
    required this.profilesController,
    required this.storage,
    required this.options,
    required this.switchFuture,
    required this.activeProfileId,
    required this.targetProfileId,
    required this.contactsBeforeSwitch,
    required this.roomsBeforeSwitch,
  });

  final ProfilesController profilesController;
  final FlutterSecureStorage storage;
  final SharedPreferencesAsync options;
  final Future<void> switchFuture;
  final String activeProfileId;
  final String targetProfileId;
  final String contactsBeforeSwitch;
  final String roomsBeforeSwitch;
}

/// Creates persisted active and target profiles, then starts a switch whose
/// first backend phase remains under `RecordingTelepathy` test control.
// ignore: unused_element
Future<PendingIdentitySwitchFixture> seedPendingIdentitySwitch({
  required RecordingTelepathy telepathy,
}) async {
  const activeProfileId = 'identity-switch-active';
  const targetProfileId = 'identity-switch-target';
  const FlutterSecureStorage storage = FlutterSecureStorage();
  final options = SharedPreferencesAsync();

  Future<void> writeProfile({
    required String id,
    required String nickname,
    required int keyOffset,
  }) async {
    await storage.write(
      key: '$id-keypair',
      value: base64Encode(
        List<int>.generate(32, (int index) => keyOffset + index),
      ),
    );
    await storage.write(key: '$id-peerId', value: '$id-peer-id');
    await storage.write(key: '$id-nickname', value: nickname);
    await storage.write(key: '$id-contacts', value: '{}');
    await storage.write(key: '$id-rooms', value: '{}');
  }

  await writeProfile(
    id: activeProfileId,
    nickname: 'Identity Switch Active',
    keyOffset: 0,
  );
  await writeProfile(
    id: targetProfileId,
    nickname: 'Identity Switch Target',
    keyOffset: 32,
  );
  await options.setStringList(
    'profilesV2',
    const <String>[activeProfileId, targetProfileId],
  );
  await options.setString('activeProfile', activeProfileId);

  final controller = ProfilesController(
    storage: storage,
    options: options,
    roomHasher: ({required List<String> peers}) => peers.join('|'),
    peerIdDeriver: ({required key}) => 'peer-${key.first}',
  );
  await controller.init(const <String>[]);
  addTearDown(controller.dispose);

  final contactsBeforeSwitch = await storage.read(
    key: '$activeProfileId-contacts',
  );
  final roomsBeforeSwitch = await storage.read(
    key: '$activeProfileId-rooms',
  );
  expect(contactsBeforeSwitch, isNotNull);
  expect(roomsBeforeSwitch, isNotNull);

  final switchFuture = controller.switchActiveProfile(
    targetProfileId,
    telepathy: telepathy,
  );
  await telepathy.prepareIdentitySwitchEntered.future;
  expect(telepathy.prepareIdentitySwitchCallers, hasLength(1),
      reason: 'fixture must leave backend preparation pending');

  addTearDown(() async {
    if (!telepathy.prepareIdentitySwitchCallers.single.isCompleted) {
      telepathy.prepareIdentitySwitchCallers.single
          .complete(FakePreparedIdentitySwitch(telepathy.recordCommit));
    }
    await switchFuture;
  });

  return PendingIdentitySwitchFixture(
    profilesController: controller,
    storage: storage,
    options: options,
    switchFuture: switchFuture,
    activeProfileId: activeProfileId,
    targetProfileId: targetProfileId,
    contactsBeforeSwitch: contactsBeforeSwitch!,
    roomsBeforeSwitch: roomsBeforeSwitch!,
  );
}

Future<void> commitIdentitySwitch(
  PendingIdentitySwitchFixture fixture,
  RecordingTelepathy telepathy,
) async {
  telepathy.prepareIdentitySwitchCallers.single
      .complete(FakePreparedIdentitySwitch(telepathy.recordCommit));
  await fixture.switchFuture;
  expect(fixture.profilesController.isIdentitySwitchPending, isFalse);
  expect(fixture.profilesController.activeProfile, fixture.targetProfileId);
  expect(telepathy.commitIdentitySwitchCalls, 1);
}
