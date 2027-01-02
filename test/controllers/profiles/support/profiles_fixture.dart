import 'dart:async';
import 'dart:convert';
import 'dart:math' show min;

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';

String joinedRoomHash({required List<String> peers}) => peers.join('|');

Future<
    ({
      ProfilesController controller,
      SharedPreferencesAsync options,
      FlutterSecureStorage storage,
      ScriptedTelepathy telepathy
    })> profilesFixture({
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
    roomHasher: joinedRoomHash,
  );
  await controller.init(const <String>[]);
  return (
    controller: controller,
    options: prefs,
    storage: secureStorage,
    telepathy: ScriptedTelepathy(),
  );
}

/// Loads what the profiles of [profilesFixture] saved, as the next start does.
Future<ProfilesController> restartedProfiles() async {
  final ProfilesController controller = ProfilesController(
    storage: const FlutterSecureStorage(),
    options: SharedPreferencesAsync(),
    roomHasher: joinedRoomHash,
  );
  await controller.init(const <String>[]);
  return controller;
}

/// The other form in which the backend reads the hexadecimal [peerId].
String base32Of(String peerId) {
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

class ScriptedSwitch implements PreparedIdentitySwitch {
  ScriptedSwitch(this.onDispose, this.onCommit);
  final void Function() onDispose;
  final Future<void> Function() onCommit;

  @override
  Future<void> commit() => onCommit();

  @override
  void dispose() => onDispose();

  @override
  bool get isDisposed => false;
}

class ScriptedTelepathy implements Telepathy {
  int commits = 0;
  int disposals = 0;

  /// The peer id and nickname of each contact given to `updateContact`.
  final List<(String, String)> updated = <(String, String)>[];

  /// The calls to `blockPeer` and `unblockPeer`, in order.
  final List<String> blocks = <String>[];

  /// The peer id and volume of each call to `setMemberOutputVolume`.
  final List<(String, double)> memberVolumes = <(String, double)>[];

  /// The peer id and volume of each contact given to `setContactOutputVolume`.
  final List<(String, double)> contactVolumes = <(String, double)>[];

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
    return ScriptedSwitch(() => disposals += 1, _commit);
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
  void setMemberOutputVolume(
          {required String peerId, required double decibel}) =>
      memberVolumes.add((peerId, decibel));

  @override
  void setContactOutputVolume({required Contact contact}) =>
      contactVolumes.add((contact.peerId(), contact.outputVolume()));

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
