import 'dart:async';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';

import '../../support/mock_app.dart';

class WindowPreparedSwitch extends Fake implements PreparedIdentitySwitch {
  @override
  Future<void> commit() async {}
}

/// The mock backend, recording what the window asks of it.
class WindowTelepathy extends MockAppTelepathy {
  WindowTelepathy({required super.stateController});

  final List<String> calls = <String>[];

  /// Holds a shutdown open until it is completed.
  Completer<void>? shuttingDown;

  @override
  Future<void> startSession({required Contact contact}) async =>
      calls.add('dial ${contact.nickname()}');

  @override
  void pauseStatistics() => calls.add('pause');

  @override
  void resumeStatistics() => calls.add('resume');

  @override
  Future<PreparedIdentitySwitch> prepareIdentitySwitch(
      {required List<int> targetKey,
      required List<Contact> targetContacts,
      required List<String> targetBlocked}) async {
    calls.add('prepare a switch');
    return WindowPreparedSwitch();
  }

  /// Holds the change to other network settings until it is completed.
  final Completer<void> restarting = Completer<void>();

  @override
  Future<AppliedNetworkSettings> applyNetworkSettings(
      {required NetworkSettings settings}) async {
    await restarting.future;
    return AppliedNetworkSettings(settings: settings);
  }

  @override
  Future<void> shutdown() async {
    calls.add('shutdown');
    await shuttingDown?.future;
  }
}

/// A profile made without the Rust core, by default the temporary one of a
/// start on which secure storage could not be opened.
class PresetProfiles extends ProfilesController {
  PresetProfiles(
    SharedPreferencesAsync options, {
    super.storage = const FlutterSecureStorage(),
    this.sessionOnly = true,
  }) : super(
            options: options,
            roomHasher: ({required List<String> peers}) => peers.join('|')) {
    profiles = <String, Profile>{
      'temporary': Profile(
        id: 'temporary',
        nickname: 'Default',
        peerId: 'peer-temporary',
        keypair: List<int>.filled(ProfilesController.identityKeyLength, 1),
        contacts: <String, Contact>{},
        rooms: <String, Room>{},
        blocked: <String, String?>{},
        memberVolumes: <String, double>{},
      ),
    };
  }

  final bool sessionOnly;

  @override
  bool get isSessionOnly => sessionOnly;
}

/// Checks new recording options until the test lets it end.
class SlowScreenshareConfig extends MockAppScreenshareConfig {
  final Completer<void> checking = Completer<void>();

  @override
  Future<void> updateRecordingConfig({
    required String encoder,
    required String device,
    required int bitrate,
    required int framerate,
    int? height,
  }) =>
      checking.future;
}

/// A keychain that finishes its writes when the test says so.
class SlowKeychain extends Fake implements FlutterSecureStorage {
  final Completer<void> disk = Completer<void>();
  final Map<String, String> records = <String, String>{};

  /// How many writes were asked for.
  int writes = 0;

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
    writes++;
    await disk.future;
    records[key] = value!;
  }
}
