import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/logging/console.dart';

/// Where the profiles are kept. The records of a profile are in secure storage
/// and the list of profiles in preferences, or both in memory while
/// [sessionOnly].
class ProfileStore {
  ProfileStore({required this.storage, required this.options});

  final FlutterSecureStorage storage;
  final SharedPreferencesAsync options;

  /// While set, the profile index in preferences is left alone, so
  /// the saved profiles are still there on the next start.
  bool sessionOnly = false;
  final Map<String, String> _sessionSecrets = <String, String>{};
  final Map<String, Object> _sessionOptions = <String, Object>{};

  /// Errors thrown by secure storage since startup began. Startup falls back
  /// to session-only profiles only when one of these escapes it.
  final Set<Object> storageFailures = Set<Object>.identity();

  Future<String?> readStorage(String key) async {
    if (sessionOnly) {
      return _sessionSecrets[key];
    }
    try {
      return await storage.read(key: key);
    } catch (error, stackTrace) {
      storageFailures.add(error);
      DebugConsole.warn(
        'secure storage read failed for $key: $error\n$stackTrace',
      );
      rethrow;
    }
  }

  Future<void> writeStorage(
      {required String key, required String value}) async {
    if (sessionOnly) {
      _sessionSecrets[key] = value;
      return;
    }
    try {
      await storage.write(key: key, value: value);
    } catch (error, stackTrace) {
      storageFailures.add(error);
      DebugConsole.warn(
        'secure storage write failed for $key: $error\n$stackTrace',
      );
      rethrow;
    }
  }

  Future<void> deleteStorage(String key) async {
    if (sessionOnly) {
      _sessionSecrets.remove(key);
      return;
    }
    try {
      await storage.delete(key: key);
    } catch (error, stackTrace) {
      storageFailures.add(error);
      DebugConsole.warn(
        'secure storage delete failed for $key: $error\n$stackTrace',
      );
      rethrow;
    }
  }

  Future<String?> getStringOption(String key) async {
    if (sessionOnly) {
      return _sessionOptions[key] as String?;
    }
    try {
      return await options.getString(key);
    } catch (error, stackTrace) {
      DebugConsole.warn('options read failed for $key: $error\n$stackTrace');
      rethrow;
    }
  }

  Future<List<String>?> getStringListOption(String key) async {
    if (sessionOnly) {
      final List<String>? value = _sessionOptions[key] as List<String>?;
      return value == null ? null : List<String>.of(value);
    }
    try {
      return await options.getStringList(key);
    } catch (error, stackTrace) {
      DebugConsole.warn(
        'options list read failed for $key: $error\n$stackTrace',
      );
      rethrow;
    }
  }

  Future<void> setStringOption(String key, String value) async {
    if (sessionOnly) {
      _sessionOptions[key] = value;
      return;
    }
    try {
      await options.setString(key, value);
    } catch (error, stackTrace) {
      DebugConsole.warn('options write failed for $key: $error\n$stackTrace');
      rethrow;
    }
  }

  Future<void> setStringListOption(String key, List<String> value) async {
    if (sessionOnly) {
      _sessionOptions[key] = List<String>.of(value);
      return;
    }
    try {
      await options.setStringList(key, value);
    } catch (error, stackTrace) {
      DebugConsole.warn(
        'options list write failed for $key: $error\n$stackTrace',
      );
      rethrow;
    }
  }
}
