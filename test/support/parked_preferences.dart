import 'dart:async';

import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/types.dart';

/// Preferences on a disk that finishes each write only when the test says so,
/// in whatever order the test picks. A real store gives no order either.
final class ParkedPreferences extends InMemorySharedPreferencesAsync {
  ParkedPreferences() : super.empty();

  /// Whether writes wait. Off while a test sets the scene.
  bool parking = false;

  final List<(String, Completer<void>)> _parked = <(String, Completer<void>)>[];

  /// The keys of the writes that wait, oldest first. A removal is listed as
  /// its key too.
  List<String> get waiting =>
      <String>[for (final (String key, _) in _parked) key];

  /// Lets the oldest waiting write of [key] reach the disk.
  void finish(String key) {
    final int index = _parked
        .indexWhere(((String, Completer<void>) write) => write.$1 == key);
    _parked.removeAt(index).$2.complete();
  }

  /// Lets the newest waiting write reach the disk.
  void finishNewest() => _parked.removeLast().$2.complete();

  Future<void> _park(String key) async {
    if (!parking) return;
    final Completer<void> finished = Completer<void>();
    _parked.add((key, finished));
    await finished.future;
  }

  @override
  Future<bool> setString(
      String key, String value, SharedPreferencesOptions options) async {
    await _park(key);
    return super.setString(key, value, options);
  }

  @override
  Future<bool> setInt(
      String key, int value, SharedPreferencesOptions options) async {
    await _park(key);
    return super.setInt(key, value, options);
  }

  @override
  Future<bool> setDouble(
      String key, double value, SharedPreferencesOptions options) async {
    await _park(key);
    return super.setDouble(key, value, options);
  }

  @override
  Future<bool> setBool(
      String key, bool value, SharedPreferencesOptions options) async {
    await _park(key);
    return super.setBool(key, value, options);
  }

  @override
  Future<bool> setStringList(
      String key, List<String> value, SharedPreferencesOptions options) async {
    await _park(key);
    return super.setStringList(key, value, options);
  }

  @override
  Future<bool> clear(ClearPreferencesParameters parameters,
      SharedPreferencesOptions options) async {
    await _park(parameters.filter.allowList?.join(',') ?? '*');
    return super.clear(parameters, options);
  }
}
