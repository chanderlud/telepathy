import 'dart:async';

import 'package:flutter/services.dart' show PlatformException;
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

class ThrowingPreferences extends SharedPreferencesAsync {
  final ThrowingPreferencesFailures failures = ThrowingPreferencesFailures();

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

class ThrowingPreferencesFailures {
  bool failActiveWrite = false;
  bool failIndexWrite = false;
}

/// Stands in for the platform keychain refusing the app, as the macOS data
/// protection keychain does for a build without a keychain entitlement.
class UnavailableStorage extends FlutterSecureStorage {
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
class HalfReadableStorage extends FlutterSecureStorage {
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
    if (!key.startsWith('alpha-')) throw UnavailableStorage._refusal();
    return super.read(key: key);
  }
}

class ThrowingStorage extends FlutterSecureStorage {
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
