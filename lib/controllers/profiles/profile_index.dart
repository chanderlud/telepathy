import 'package:telepathy/controllers/profiles/profile_records.dart';
import 'package:telepathy/controllers/profiles/profile_store.dart';
import 'package:telepathy/core/logging/console.dart';

/// The list of profiles in preferences, and the list of the profiles whose
/// deletion has begun.
class ProfileIndex {
  ProfileIndex(this._store, this._records);

  static const String profilesKey = 'profilesV2';
  static const String _deletionTombstonesKey = 'profileDeletionTombstones';

  final ProfileStore _store;
  final ProfileRecords _records;

  /// Must run before [id] leaves the profile index or its records are deleted,
  /// so that [retryTombstonedDeletions] can finish an interrupted deletion at
  /// the next startup.
  Future<void> recordDeletionIntent(String id) async {
    final List<String> tombstones = dedupe(
      await _store.getStringListOption(_deletionTombstonesKey) ??
          const <String>[],
    );
    if (!tombstones.contains(id)) {
      tombstones.add(id);
      await _store.setStringListOption(_deletionTombstonesKey, tombstones);
    }
  }

  /// Call only after the records of [id] are gone from secure storage.
  Future<void> clearDeletionIntent(String id) async {
    final List<String> tombstones = dedupe(
      await _store.getStringListOption(_deletionTombstonesKey) ??
          const <String>[],
    );
    if (tombstones.isEmpty || !tombstones.contains(id)) {
      return;
    }
    tombstones.remove(id);
    await _store.setStringListOption(_deletionTombstonesKey, tombstones);
  }

  Future<void> retryTombstonedDeletions() async {
    final List<String> indexedIds = dedupe(
      await _store.getStringListOption(profilesKey) ?? const <String>[],
    );
    final List<String> tombstones = dedupe(
      await _store.getStringListOption(_deletionTombstonesKey) ??
          const <String>[],
    );
    final List<String> remaining = <String>[];

    for (final String id in tombstones) {
      if (indexedIds.contains(id)) {
        continue;
      }
      try {
        await _records.deleteProfileStorage(id);
      } catch (error, stackTrace) {
        DebugConsole.warn(
          'startup storage cleanup retry failed for profile $id: '
          '$error\n$stackTrace',
        );
        remaining.add(id);
      }
    }
    await _store.setStringListOption(_deletionTombstonesKey, remaining);
  }

  List<String> dedupe(List<String> values) {
    final Set<String> seen = <String>{};
    final List<String> result = <String>[];

    for (final String value in values) {
      final String clean = value.trim();
      if (clean.isEmpty || !seen.add(clean)) {
        continue;
      }
      result.add(clean);
    }

    return result;
  }
}
