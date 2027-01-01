import 'package:flutter/services.dart' show PlatformException;
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/types.dart';

/// Preferences that fail to write or remove the keys in [refused], as a store
/// on a full disk does for the writes that no longer fit.
final class RefusingPreferences extends InMemorySharedPreferencesAsync {
  RefusingPreferences() : super.empty();

  final Set<String> refused = <String>{};

  Future<void> _check(String key) async {
    if (refused.contains(key)) {
      throw PlatformException(code: 'no-space', message: key);
    }
  }

  @override
  Future<bool> setString(
      String key, String value, SharedPreferencesOptions options) async {
    await _check(key);
    return super.setString(key, value, options);
  }

  @override
  Future<bool> setInt(
      String key, int value, SharedPreferencesOptions options) async {
    await _check(key);
    return super.setInt(key, value, options);
  }

  @override
  Future<bool> setDouble(
      String key, double value, SharedPreferencesOptions options) async {
    await _check(key);
    return super.setDouble(key, value, options);
  }

  @override
  Future<bool> setBool(
      String key, bool value, SharedPreferencesOptions options) async {
    await _check(key);
    return super.setBool(key, value, options);
  }

  @override
  Future<bool> setStringList(
      String key, List<String> value, SharedPreferencesOptions options) async {
    await _check(key);
    return super.setStringList(key, value, options);
  }

  @override
  Future<bool> clear(ClearPreferencesParameters parameters,
      SharedPreferencesOptions options) async {
    for (final String key in parameters.filter.allowList ?? <String>{}) {
      await _check(key);
    }
    return super.clear(parameters, options);
  }
}
