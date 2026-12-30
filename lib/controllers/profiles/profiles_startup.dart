part of 'profiles_controller.dart';

/// Loads the profiles when the app starts.
extension _ProfilesStartup on ProfilesController {
  Future<void> _init(List<String> args) async {
    _initialized = false;
    _store.storageFailures.clear();

    try {
      await _loadProfiles(args);
    } catch (error) {
      if (_store.sessionOnly || !_store.storageFailures.contains(error)) {
        rethrow;
      }
      // The macOS keychain refuses an app without a keychain entitlement, such
      // as an unsigned build, and a Linux session may have no keyring.
      const String message = 'Secure storage is unavailable, so profiles '
          'will not be saved this session';
      debugPrint('$message: $error');
      DebugConsole.error('$message: $error');
      _store.sessionOnly = true;
      await _loadProfiles(args);
    }

    _initialized = true;
    _safeNotifyListeners();
  }

  Future<void> _loadProfiles(List<String> args) async {
    _activeProfile = '';
    profiles = <String, Profile>{};

    // Runs first, so that the records of a deleted profile cannot become switch
    // targets. An id in the profile index is live even when it has a tombstone.
    await _index.retryTombstonedDeletions();

    final List<String> profileIds = _index.dedupe(
      await _store.getStringListOption(ProfileIndex.profilesKey) ??
          const <String>[],
    );

    final List<String> badProfileIds = <String>[];

    for (final String id in profileIds) {
      try {
        final Profile? profile = await _records.loadProfile(id);
        if (profile == null) {
          badProfileIds.add(id);
          continue;
        }
        profiles[id] = profile;
      } catch (error, stackTrace) {
        DebugConsole.warn(
          'profile $id failed to load due to storage error: $error\n$stackTrace',
        );
        rethrow;
      }
    }

    if (badProfileIds.isNotEmpty) {
      DebugConsole.warn(
        'Ignoring invalid profiles from ${ProfileIndex.profilesKey}: ${badProfileIds.join(', ')}',
      );
      // Keep secure-storage data intact. Only repair the profile index so startup
      // does not repeatedly trip over corrupted or half-written records.
      await _persistProfileIds();
    }

    if (profiles.isEmpty) {
      final String defaultId = await _createProfile(
        ProfilesController._defaultProfileNickname,
        notify: false,
      );
      await _setActiveProfile(defaultId);
    } else {
      String selectedId =
          await _store.getStringOption(ProfilesController._activeProfileKey) ??
              '';
      if (!profiles.containsKey(selectedId)) {
        selectedId = profiles.keys.first;
      }

      final String? override = args.elementAtOrNull(0);
      if (override != null && override.trim().isNotEmpty) {
        MapEntry<String, Profile>? match;
        for (final MapEntry<String, Profile> entry in profiles.entries) {
          if (entry.key == override || entry.value.nickname == override) {
            match = entry;
            break;
          }
        }
        if (match != null) {
          selectedId = match.key;
        } else {
          DebugConsole.warn('Profile override not found: $override');
        }
      }

      await _setActiveProfile(selectedId);
    }
  }
}
