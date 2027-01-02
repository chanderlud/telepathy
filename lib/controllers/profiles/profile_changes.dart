part of 'profiles_controller.dart';

/// Creates, deletes and switches profiles. Each runs in its turn of the
/// controller's queue.
extension _ProfileChanges on ProfilesController {
  Future<String> _createProfile(String nickname, {bool notify = true}) async {
    final String cleanNickname = nickname.trim().isEmpty
        ? ProfileRecords.unnamedProfileNickname
        : nickname;
    final String id = const Uuid().v4();

    try {
      late final String peerId;
      late final Uint8List keypair;
      try {
        (peerId, keypair) = generateKeys();
      } catch (error, stackTrace) {
        DebugConsole.warn(
            'failed to generate profile keys: ${errorText(error)}\n$stackTrace');
        rethrow;
      }

      final Profile profile = Profile(
        id: id,
        nickname: cleanNickname,
        peerId: peerId,
        keypair: keypair,
        contacts: <String, Contact>{},
        rooms: <String, Room>{},
        blocked: <String, String?>{},
        memberVolumes: <String, double>{},
      );

      profiles[id] = profile;
      await _records.writeProfile(profile);
      await _persistProfileIds();
    } catch (error, stackTrace) {
      await _cleanupFailedProfileCreation(id);
      Error.throwWithStackTrace(error, stackTrace);
    }

    if (notify) {
      _safeNotifyListeners();
    }

    return id;
  }

  Future<void> _cleanupFailedProfileCreation(String id) async {
    try {
      await _index.recordDeletionIntent(id);
    } catch (error, stackTrace) {
      DebugConsole.warn(
        'failed to tombstone profile $id after create error; retaining its '
        'index and storage: $error\n$stackTrace',
      );
      return;
    }

    profiles.remove(id);
    try {
      await _persistProfileIds();
    } catch (error, stackTrace) {
      DebugConsole.warn(
        'failed to exclude profile $id from the profile index after create '
        'error; retaining its storage: $error\n$stackTrace',
      );
      return;
    }

    try {
      await _records.deleteProfileStorage(id);
      await _index.clearDeletionIntent(id);
    } catch (error, stackTrace) {
      DebugConsole.warn(
        'failed to delete profile $id storage after create error: '
        '$error\n$stackTrace',
      );
    }
  }

  Future<void> _removeProfile(String id, {required Telepathy telepathy}) async {
    if (!profiles.containsKey(id)) {
      DebugConsole.warn('removeProfile called for unknown profile: $id');
      return;
    }

    if (id == _activeProfile) {
      final String replacementId = await _replacementProfileId(id);
      await _switchActiveProfile(replacementId, telepathy: telepathy);
    }

    await _removeInactiveProfile(id);
  }

  Future<String> _replacementProfileId(String deletedId) async {
    for (final String id in profiles.keys) {
      if (id != deletedId) {
        return id;
      }
    }
    return _createProfile(ProfilesController._defaultProfileNickname,
        notify: false);
  }

  Future<void> _removeInactiveProfile(String id) async {
    await _index.recordDeletionIntent(id);
    final List<String> remainingIds = profiles.keys
        .where((String profileId) => profileId != id)
        .toList(growable: false);
    await _persistProfileIds(remainingIds);
    profiles.remove(id);

    try {
      await _records.deleteProfileStorage(id);
      await _index.clearDeletionIntent(id);
    } finally {
      _safeNotifyListeners();
    }
  }

  Future<void> _switchActiveProfile(
    String id, {
    required Telepathy telepathy,
  }) async {
    if (!profiles.containsKey(id)) {
      DebugConsole.warn('switch to unknown profile: $id');
      return;
    }
    if (id == _activeProfile) {
      return;
    }

    final Profile target = profiles[id]!;

    _isIdentitySwitchPending = true;
    _safeNotifyListeners();

    try {
      await _admissionChanges.add(() async {
        final List<Contact> snapshot =
            target.contacts.values.map((Contact c) => c.pubClone()).toList();
        final PreparedIdentitySwitch prepared =
            await telepathy.prepareIdentitySwitch(
          targetKey: target.keypair,
          targetContacts: snapshot,
          targetBlocked: target.blocked.keys.toList(),
        );
        try {
          await _store.setStringOption(
              ProfilesController._activeProfileKey, id);
        } catch (error, stackTrace) {
          prepared.dispose();
          Error.throwWithStackTrace(error, stackTrace);
        }

        _activeProfile = id;
        await prepared.commit();
      });
    } finally {
      _isIdentitySwitchPending = false;
      _safeNotifyListeners();
    }
  }

  Future<void> _setActiveProfile(String id) async {
    await _store.setStringOption(ProfilesController._activeProfileKey, id);
    _activeProfile = id;
  }
}
