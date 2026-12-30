import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/flutter/peer_ids.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/logging/frontend_errors.dart';
import 'package:telepathy/controllers/turn_queue.dart';
import 'package:telepathy/models/index.dart';
import 'package:uuid/uuid.dart';

typedef RoomHasher = String Function({required List<String> peers});

/// Injectable, like the other function types here, so the mock backend works
/// without the Rust bridge.
typedef ContactFactory = Contact Function(
    {required String nickname, required String peerId});

typedef PeerIdValidator = bool Function(String peerId);

typedef PeerIdDeriver = String Function({required List<int> key});

class ProfilesController with ChangeNotifier {
  static const String _profilesKey = 'profilesV2';
  static const String _activeProfileKey = 'activeProfile';
  static const String _defaultProfileNickname = 'Default';
  static const String _unnamedProfileNickname = 'Unnamed Profile';
  static const double _minContactOutputVolumeDb = -15.0;
  static const double _maxContactOutputVolumeDb = 15.0;
  static const String _deletionTombstonesKey = 'profileDeletionTombstones';

  /// Iroh SecretKey length. A profile whose stored keypair has another length
  /// is not loaded, because the backend could not switch to it.
  static const int identityKeyLength = 32;

  final FlutterSecureStorage storage;
  final SharedPreferencesAsync options;
  final RoomHasher roomHasher;
  final ContactFactory _contactFactory;
  final PeerIdValidator _peerIdValidator;
  final PeerIdDeriver _peerIdDeriver;

  ProfilesController({
    required this.storage,
    required this.options,
    this.roomHasher = roomHash,
    ContactFactory contactFactory = Contact.new,
    PeerIdValidator peerIdValidator = _defaultPeerIdValidator,
    PeerIdDeriver peerIdDeriver = peerIdFromKey,
  })  : _contactFactory = contactFactory,
        _peerIdValidator = peerIdValidator,
        _peerIdDeriver = peerIdDeriver;

  static bool _defaultPeerIdValidator(String peerId) =>
      validatePeerId(peerId: peerId);

  bool isValidPeerId(String peerId) => _peerIdValidator(peerId);

  String hashRoomPeers(List<String> peers) => roomHasher(peers: peers);

  Map<String, Profile> profiles = <String, Profile>{};

  /// Empty until [init] completes. After that it changes only together with the
  /// backend's identity.
  String _activeProfile = '';

  String get activeProfile => _activeProfile;

  bool _isIdentitySwitchPending = false;

  bool get isIdentitySwitchPending => _isIdentitySwitchPending;

  bool _initialized = false;
  bool _disposed = false;
  final TurnQueue _operations = TurnQueue();

  /// Changes to whom the backend admits. They do not wait for [_operations], where a
  /// slow save would keep a blocked peer connected. A profile switch takes a turn here
  /// too, because it replaces the backend's block list.
  final TurnQueue _admissionChanges = TurnQueue();

  /// While [isSessionOnly], the profile index in preferences is left alone, so
  /// the saved profiles are still there on the next start.
  bool _sessionOnly = false;
  final Map<String, String> _sessionSecrets = <String, String>{};
  final Map<String, Object> _sessionOptions = <String, Object>{};

  /// Errors thrown by secure storage since [init] began. Startup falls back
  /// to session-only profiles only when one of these escapes it.
  final Set<Object> _storageFailures = Set<Object>.identity();

  bool get isInitialized => _initialized;

  /// True when secure storage was unavailable at startup, so profiles,
  /// contacts, and rooms last only until the app quits.
  bool get isSessionOnly => _sessionOnly;

  bool get hasActiveProfile => profiles.containsKey(activeProfile);

  Profile get currentProfile => _currentProfile();

  Map<String, Contact> get contacts => _currentProfile().contacts;

  Map<String, Room> get rooms => _currentProfile().rooms;

  /// Nicknames of the blocked peers by Peer ID, see [Profile.blocked].
  Map<String, String?> get blocked => _currentProfile().blocked;

  List<int> get keypair => _currentProfile().keypair;

  String get peerId => _currentProfile().peerId;

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }

  Future<void> init(List<String> args) {
    return _enqueue(() => _init(args));
  }

  Future<void> _init(List<String> args) async {
    _initialized = false;
    _storageFailures.clear();

    try {
      await _loadProfiles(args);
    } catch (error) {
      if (_sessionOnly || !_storageFailures.contains(error)) {
        rethrow;
      }
      // The macOS keychain refuses an app without a keychain entitlement, such
      // as an unsigned build, and a Linux session may have no keyring.
      const String message = 'Secure storage is unavailable, so profiles '
          'will not be saved this session';
      debugPrint('$message: $error');
      DebugConsole.error('$message: $error');
      _sessionOnly = true;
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
    await _retryTombstonedDeletions();

    final List<String> profileIds = _dedupe(
      await _getStringListOption(_profilesKey) ?? const <String>[],
    );

    final List<String> badProfileIds = <String>[];

    for (final String id in profileIds) {
      try {
        final Profile? profile = await _loadProfile(id);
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
        'Ignoring invalid profiles from $_profilesKey: ${badProfileIds.join(', ')}',
      );
      // Keep secure-storage data intact. Only repair the profile index so startup
      // does not repeatedly trip over corrupted or half-written records.
      await _persistProfileIds();
    }

    if (profiles.isEmpty) {
      final String defaultId = await _createProfile(
        _defaultProfileNickname,
        notify: false,
      );
      await _setActiveProfile(defaultId);
    } else {
      String selectedId = await _getStringOption(_activeProfileKey) ?? '';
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

  /// Throws a [DartError] when the peer id is invalid.
  Contact addContact(String nickname, String peerId,
      {required Telepathy telepathy}) {
    final Profile profile = _currentProfile();

    late final Contact contact;
    late final String contactId;
    try {
      contact = _contactFactory(nickname: nickname, peerId: peerId);
      contactId = contact.id();
    } catch (error, stackTrace) {
      DebugConsole.warn('invalid contact: ${errorText(error)}\n$stackTrace');
      rethrow;
    }

    profile.contacts[contactId] = contact;
    unawaited(saveContact(contact, telepathy: telepathy));
    return contact;
  }

  Contact? getContact(String id) {
    return contacts[id];
  }

  /// The contact with [peerId], which is not the key of [contacts].
  Contact? contactWithPeerId(String peerId) => contacts.values
      .where((Contact contact) => contact.peerId() == peerId)
      .firstOrNull;

  /// The nickname of a contact or blocked peer.
  String? nicknameOf(String peerId) =>
      contactWithPeerId(peerId)?.nickname() ?? blocked[canonicalPeerId(peerId)];

  /// The form the backend writes [peerId] in. It also reads others, so an ID the
  /// user typed or pasted can differ from a saved one of the same peer.
  String canonicalPeerId(String peerId) {
    try {
      return _contactFactory(nickname: '', peerId: peerId).peerId();
    } catch (_) {
      return peerId;
    }
  }

  /// The blocked ones of [peerIds], as they are written in [blocked].
  List<String> blockedAmong(Iterable<String> peerIds) {
    if (blocked.isEmpty) return const <String>[];
    return peerIds.map(canonicalPeerId).where(blocked.containsKey).toList();
  }

  /// Removes the contact with [peerId] and has the backend refuse the peer. Saved
  /// rooms keep it. The block is in effect even when saving it fails.
  Future<void> blockPeer(String peerId, {required Telepathy telepathy}) async {
    final Profile profile = _currentProfile();
    final String blockedId = canonicalPeerId(peerId);
    if (blockedId == profile.peerId) return;

    profile.blocked[blockedId] = nicknameOf(blockedId);
    profile.contacts
        .removeWhere((_, Contact contact) => contact.peerId() == blockedId);
    _safeNotifyListeners();
    await Future.wait(<Future<void>>[
      _admissionChanges.add(() async {
        if (profile.id == _activeProfile) {
          await telepathy.blockPeer(peerId: blockedId);
        }
      }),
      // Loading drops a contact that is also blocked, so the block goes first.
      _enqueueSave(() => _saveBlockedFor(profile.id)),
      _enqueueSave(() => _saveContactsFor(profile.id)),
    ]);
  }

  /// Lets [peerId] be added again. It does not become a contact.
  Future<void> unblockPeer(String peerId, {required Telepathy telepathy}) {
    final Profile profile = _currentProfile();
    final String blockedId = canonicalPeerId(peerId);
    profile.blocked.remove(blockedId);
    _safeNotifyListeners();
    return Future.wait(<Future<void>>[
      _admissionChanges.add(() async {
        if (profile.id == _activeProfile) {
          telepathy.unblockPeer(peerId: blockedId);
        }
      }),
      _enqueueSave(() => _saveBlockedFor(profile.id)),
    ]);
  }

  void removeContact(Contact contact) {
    final Profile profile = _currentProfile();

    late final String contactId;
    try {
      contactId = contact.id();
    } catch (error) {
      DebugConsole.warn('contact was not removed because its id is invalid: '
          '${errorText(error)}');
      return;
    }

    if (profile.contacts.remove(contactId) != null) {
      _safeNotifyListeners();
      unawaited(_enqueueSave(() => _saveContactsFor(profile.id)));
    }
  }

  /// Saves [contact] after it was added or changed, and gives the backend the
  /// same version. The backend admits only the contacts it was given.
  Future<void> saveContact(Contact contact, {required Telepathy telepathy}) {
    final Profile profile = _currentProfile();
    _safeNotifyListeners();
    return _enqueueSave(() {
      // Profile switches run in this queue too, so by now another profile can
      // be active, or the contact deleted.
      if (profile.id == _activeProfile &&
          profile.contacts.containsValue(contact)) {
        telepathy.updateContact(contact: contact);
      }
      return _saveContactsFor(profile.id);
    });
  }

  Room addRoom(String nickname, List<String> peerIds) {
    final Profile profile = _currentProfile();
    final List<String> roomPeerIds = List<String>.from(peerIds);

    late final Room room;
    try {
      room = Room(
        id: roomHasher(peers: roomPeerIds),
        peerIds: roomPeerIds,
        nickname: nickname,
      );
    } catch (error, stackTrace) {
      DebugConsole.warn('invalid room: ${errorText(error)}\n$stackTrace');
      rethrow;
    }

    profile.rooms[room.id] = room;
    _safeNotifyListeners();
    unawaited(_enqueueSave(() => _saveRoomsFor(profile.id)));
    return room;
  }

  Room? tryAddRoom(String nickname, List<String> peerIds) {
    try {
      return addRoom(nickname, peerIds);
    } catch (error) {
      DebugConsole.warn('room was not added: ${errorText(error)}');
      return null;
    }
  }

  void removeRoom(Room room) {
    final Profile profile = _currentProfile();

    Room? removedRoom = profile.rooms.remove(room.id);

    if (removedRoom == null) {
      String? roomKey;
      for (final MapEntry<String, Room> entry in profile.rooms.entries) {
        if (identical(entry.value, room)) {
          roomKey = entry.key;
          break;
        }
      }

      if (roomKey == null) {
        return;
      }

      removedRoom = profile.rooms.remove(roomKey);
    }

    if (removedRoom == null) {
      return;
    }

    _safeNotifyListeners();
    unawaited(_enqueueSave(() => _saveRoomsFor(profile.id)));
  }

  Future<void> saveRooms() {
    final String profileId = _currentProfile().id;
    _safeNotifyListeners();
    return _enqueueSave(() => _saveRoomsFor(profileId));
  }

  Future<String> createProfile(String nickname) {
    return _enqueue(() => _createProfile(nickname));
  }

  Future<String> _createProfile(String nickname, {bool notify = true}) async {
    final String cleanNickname =
        nickname.trim().isEmpty ? _unnamedProfileNickname : nickname;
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
      );

      profiles[id] = profile;
      await _writeProfile(profile);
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

  Future<void> removeProfile(String id, {required Telepathy telepathy}) {
    return _enqueue(() => _removeProfile(id, telepathy: telepathy));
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
    return _createProfile(_defaultProfileNickname, notify: false);
  }

  Future<void> _removeInactiveProfile(String id) async {
    await _recordDeletionIntent(id);
    final List<String> remainingIds = profiles.keys
        .where((String profileId) => profileId != id)
        .toList(growable: false);
    await _persistProfileIds(remainingIds);
    profiles.remove(id);

    try {
      await _deleteProfileStorage(id);
      await _clearDeletionIntent(id);
    } finally {
      _safeNotifyListeners();
    }
  }

  /// Stores the new active profile and gives the backend its identity. Startup
  /// uses [_setActiveProfile], which leaves the backend alone.
  Future<void> switchActiveProfile(
    String id, {
    required Telepathy telepathy,
  }) {
    return _enqueue(() => _switchActiveProfile(id, telepathy: telepathy));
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
          await _setStringOption(_activeProfileKey, id);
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
    await _setStringOption(_activeProfileKey, id);
    _activeProfile = id;
  }

  Future<Map<String, Contact>> loadContacts(String id) async {
    final Map<String, Contact> contacts = <String, Contact>{};
    final String? contactsStr = await _readStorage('$id-contacts');

    if (contactsStr == null || contactsStr.trim().isEmpty) {
      return contacts;
    }

    final Map<String, dynamic> contactsMap = _decodeJsonMap(
      contactsStr,
      '$id-contacts',
    );

    for (final MapEntry<String, dynamic> entry in contactsMap.entries) {
      final Map<String, dynamic>? contactMap = _asMap(entry.value);
      if (contactMap == null) {
        DebugConsole.warn(
            'invalid contact ${entry.key} in $id-contacts: not a map');
        continue;
      }

      final Object? nickname = contactMap['nickname'];
      final Object? peerId = contactMap['peerId'];
      final double outputVolume = _normalizeContactOutputVolume(
        contactMap['outputVolume'],
        entry.key,
      );

      if (nickname is! String || peerId is! String) {
        DebugConsole.warn(
            'invalid contact ${entry.key} in $id-contacts: missing nickname or peerId');
        continue;
      }

      try {
        contacts[entry.key] = Contact.fromParts(
          id: entry.key,
          nickname: nickname,
          peerId: peerId,
          outputVolume: outputVolume,
        );
      } catch (error) {
        DebugConsole.warn(
            'invalid contact "$nickname" (${entry.key}) in $id-contacts: '
            '${errorText(error)}');
      }
    }

    return contacts;
  }

  Future<Map<String, Room>> loadRooms(String id) async {
    final Map<String, Room> rooms = <String, Room>{};
    final String? roomStr = await _readStorage('$id-rooms');

    if (roomStr == null || roomStr.trim().isEmpty) {
      return rooms;
    }

    final Map<String, dynamic> roomMap = _decodeJsonMap(roomStr, '$id-rooms');

    for (final MapEntry<String, dynamic> entry in roomMap.entries) {
      final Map<String, dynamic>? value = _asMap(entry.value);
      if (value == null) {
        DebugConsole.warn('invalid room ${entry.key} in $id-rooms: not a map');
        continue;
      }

      try {
        rooms[entry.key] = Room.fromJson(value);
      } catch (error) {
        // The hash is refused with the unreadable member ID as the message.
        final String reason = error is DartError
            ? 'cannot read the member ID "${error.message}"'
            : '$error';
        DebugConsole.warn('invalid room "${value['nickname']}" (${entry.key}) '
            'in $id-rooms: $reason');
      }
    }

    return rooms;
  }

  Future<Map<String, String?>> _loadBlocked(String id) async {
    final String? encoded = await _readStorage('$id-blocked');
    if (encoded == null || encoded.trim().isEmpty) {
      return <String, String?>{};
    }

    return _decodeJsonMap(encoded, '$id-blocked')
        .map((String peerId, dynamic record) {
      final Object? nickname = _asMap(record)?['nickname'];
      return MapEntry<String, String?>(
          peerId, nickname is String ? nickname : null);
    });
  }

  Future<Profile?> _loadProfile(String id) async {
    if (id.trim().isEmpty) {
      DebugConsole.warn('ignoring empty profile id');
      return null;
    }

    final String? keyStr = await _readStorage('$id-keypair');

    if (keyStr == null || keyStr.trim().isEmpty) {
      DebugConsole.warn('profile $id is missing keypair');
      return null;
    }

    late final List<int> keyBytes;
    try {
      keyBytes = base64Decode(keyStr);
    } catch (error) {
      DebugConsole.warn('profile $id has invalid base64 keypair: $error');
      return null;
    }

    if (keyBytes.length != identityKeyLength) {
      DebugConsole.warn(
        'profile $id has malformed keypair: expected '
        '$identityKeyLength bytes, got ${keyBytes.length}; '
        'rejecting so this profile cannot become a switch target',
      );
      return null;
    }

    final String nickname =
        await _readStorage('$id-nickname') ?? _unnamedProfileNickname;

    final Map<String, String?> blocked = await _loadBlocked(id);
    final Map<String, Contact> contacts = await loadContacts(id)
      ..removeWhere(
          (_, Contact contact) => blocked.containsKey(contact.peerId()));

    return Profile(
      id: id,
      nickname: nickname.trim().isEmpty ? _unnamedProfileNickname : nickname,
      peerId: _peerIdDeriver(key: keyBytes),
      keypair: keyBytes,
      contacts: contacts,
      rooms: await loadRooms(id),
      blocked: blocked,
    );
  }

  Future<void> _saveBlockedFor(String profileId) async {
    final Profile? profile = profiles[profileId];
    if (profile == null) {
      DebugConsole.warn('cannot save blocks for missing profile: $profileId');
      return;
    }

    await _writeStorage(
      key: '$profileId-blocked',
      value: jsonEncode(<String, Map<String, String?>>{
        for (final MapEntry<String, String?> entry in profile.blocked.entries)
          entry.key: <String, String?>{'nickname': entry.value},
      }),
    );
  }

  Future<void> _saveContactsFor(String profileId) async {
    final Profile? profile = profiles[profileId];
    if (profile == null) {
      DebugConsole.warn('cannot save contacts for missing profile: $profileId');
      return;
    }

    final Map<String, Map<String, dynamic>> contactsMap =
        <String, Map<String, dynamic>>{};

    for (final MapEntry<String, Contact> entry in profile.contacts.entries) {
      try {
        contactsMap[entry.key] = <String, dynamic>{
          'nickname': entry.value.nickname(),
          'peerId': entry.value.peerId(),
          'outputVolume': entry.value.outputVolume(),
        };
      } catch (error) {
        DebugConsole.warn(
            'skipping contact ${entry.key} during save: ${errorText(error)}');
      }
    }

    await _writeStorage(
      key: '$profileId-contacts',
      value: jsonEncode(contactsMap),
    );
  }

  Future<void> _saveRoomsFor(String profileId) async {
    final Profile? profile = profiles[profileId];
    if (profile == null) {
      DebugConsole.warn('cannot save rooms for missing profile: $profileId');
      return;
    }

    final Map<String, Map<String, dynamic>> roomMap =
        <String, Map<String, dynamic>>{};

    for (final MapEntry<String, Room> entry in profile.rooms.entries) {
      try {
        roomMap[entry.key] = entry.value.toJson();
      } catch (error) {
        DebugConsole.warn(
            'skipping room ${entry.key} during save: ${errorText(error)}');
      }
    }

    await _writeStorage(
      key: '$profileId-rooms',
      value: jsonEncode(roomMap),
    );
  }

  Future<void> _writeProfile(Profile profile) async {
    await _writeStorage(
      key: '${profile.id}-keypair',
      value: base64Encode(profile.keypair),
    );
    // Loading derives the peer ID from the key. It is still stored because
    // older versions skip a profile without one.
    await _writeStorage(key: '${profile.id}-peerId', value: profile.peerId);
    await _writeStorage(key: '${profile.id}-contacts', value: jsonEncode({}));
    await _writeStorage(key: '${profile.id}-rooms', value: jsonEncode({}));
    await _writeStorage(key: '${profile.id}-nickname', value: profile.nickname);
  }

  Future<void> _cleanupFailedProfileCreation(String id) async {
    try {
      await _recordDeletionIntent(id);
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
      await _deleteProfileStorage(id);
      await _clearDeletionIntent(id);
    } catch (error, stackTrace) {
      DebugConsole.warn(
        'failed to delete profile $id storage after create error: '
        '$error\n$stackTrace',
      );
    }
  }

  Future<void> _deleteProfileStorage(String id) async {
    final List<String> keys = <String>[
      '$id-keypair',
      '$id-peerId',
      '$id-contacts',
      '$id-rooms',
      '$id-blocked',
      '$id-nickname',
    ];
    Object? firstError;
    StackTrace? firstStackTrace;

    for (final String key in keys) {
      try {
        await _deleteStorage(key);
      } catch (error, stackTrace) {
        firstError ??= error;
        firstStackTrace ??= stackTrace;
      }
    }

    if (firstError != null) {
      Error.throwWithStackTrace(firstError, firstStackTrace!);
    }
  }

  Future<void> _persistProfileIds([List<String>? ids]) async {
    await _setStringListOption(
      _profilesKey,
      ids ?? profiles.keys.toList(growable: false),
    );
  }

  /// Must run before [id] leaves the profile index or its records are deleted,
  /// so that [_retryTombstonedDeletions] can finish an interrupted deletion at
  /// the next startup.
  Future<void> _recordDeletionIntent(String id) async {
    final List<String> tombstones = _dedupe(
      await _getStringListOption(_deletionTombstonesKey) ?? const <String>[],
    );
    if (!tombstones.contains(id)) {
      tombstones.add(id);
      await _setStringListOption(_deletionTombstonesKey, tombstones);
    }
  }

  /// Call only after the records of [id] are gone from secure storage.
  Future<void> _clearDeletionIntent(String id) async {
    final List<String> tombstones = _dedupe(
      await _getStringListOption(_deletionTombstonesKey) ?? const <String>[],
    );
    if (tombstones.isEmpty || !tombstones.contains(id)) {
      return;
    }
    tombstones.remove(id);
    await _setStringListOption(_deletionTombstonesKey, tombstones);
  }

  Future<void> _retryTombstonedDeletions() async {
    final List<String> indexedIds = _dedupe(
      await _getStringListOption(_profilesKey) ?? const <String>[],
    );
    final List<String> tombstones = _dedupe(
      await _getStringListOption(_deletionTombstonesKey) ?? const <String>[],
    );
    final List<String> remaining = <String>[];

    for (final String id in tombstones) {
      if (indexedIds.contains(id)) {
        continue;
      }
      try {
        await _deleteProfileStorage(id);
      } catch (error, stackTrace) {
        DebugConsole.warn(
          'startup storage cleanup retry failed for profile $id: '
          '$error\n$stackTrace',
        );
        remaining.add(id);
      }
    }
    await _setStringListOption(_deletionTombstonesKey, remaining);
  }

  Profile _currentProfile() {
    final Profile? profile = profiles[activeProfile];
    if (profile != null) {
      return profile;
    }

    if (profiles.isNotEmpty) {
      final String fallbackId = profiles.keys.first;
      DebugConsole.warn(
        'active profile "$activeProfile" is invalid; falling back to "$fallbackId"',
      );
      _activeProfile = fallbackId;
      unawaited(
        _enqueue(() => _setStringOption(_activeProfileKey, fallbackId)),
      );
      return profiles[fallbackId]!;
    }

    throw StateError(
      'ProfilesController has no profiles. Call init() before using profile data.',
    );
  }

  /// Completes once every change made so far was written.
  Future<void> settled() => _operations.settled;

  /// Hands the contacts and rooms that wait to be saved to the store at once,
  /// unless a change to the profiles is under way.
  void saveNow() => _operations.startWaiting();

  /// Queues the single write of all contacts, rooms or blocked peers. In a browser the
  /// secure storage encrypts first, so two writes at once can end in either
  /// order, and each has to wait for its turn.
  Future<void> _enqueueSave(Future<void> Function() save) =>
      _enqueue(save, mayStartEarly: !kIsWeb);

  Future<T> _enqueue<T>(Future<T> Function() operation,
      {bool mayStartEarly = false}) {
    final Future<T> result =
        _operations.add(operation, mayStartEarly: mayStartEarly);
    unawaited(result.then<void>(
      (_) {},
      onError: (Object error, StackTrace stackTrace) {
        DebugConsole.warn(
            'profile operation failed: ${errorText(error)}\n$stackTrace');
      },
    ));
    return result;
  }

  Future<String?> _readStorage(String key) async {
    if (_sessionOnly) {
      return _sessionSecrets[key];
    }
    try {
      return await storage.read(key: key);
    } catch (error, stackTrace) {
      _storageFailures.add(error);
      DebugConsole.warn(
        'secure storage read failed for $key: $error\n$stackTrace',
      );
      rethrow;
    }
  }

  Future<void> _writeStorage(
      {required String key, required String value}) async {
    if (_sessionOnly) {
      _sessionSecrets[key] = value;
      return;
    }
    try {
      await storage.write(key: key, value: value);
    } catch (error, stackTrace) {
      _storageFailures.add(error);
      DebugConsole.warn(
        'secure storage write failed for $key: $error\n$stackTrace',
      );
      rethrow;
    }
  }

  Future<void> _deleteStorage(String key) async {
    if (_sessionOnly) {
      _sessionSecrets.remove(key);
      return;
    }
    try {
      await storage.delete(key: key);
    } catch (error, stackTrace) {
      _storageFailures.add(error);
      DebugConsole.warn(
        'secure storage delete failed for $key: $error\n$stackTrace',
      );
      rethrow;
    }
  }

  Future<String?> _getStringOption(String key) async {
    if (_sessionOnly) {
      return _sessionOptions[key] as String?;
    }
    try {
      return await options.getString(key);
    } catch (error, stackTrace) {
      DebugConsole.warn('options read failed for $key: $error\n$stackTrace');
      rethrow;
    }
  }

  Future<List<String>?> _getStringListOption(String key) async {
    if (_sessionOnly) {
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

  Future<void> _setStringOption(String key, String value) async {
    if (_sessionOnly) {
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

  Future<void> _setStringListOption(String key, List<String> value) async {
    if (_sessionOnly) {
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

  Map<String, dynamic> _decodeJsonMap(String encoded, String storageKey) {
    try {
      final Object? decoded = jsonDecode(encoded);
      final Map<String, dynamic>? map = _asMap(decoded);
      if (map == null) {
        DebugConsole.warn('invalid JSON for $storageKey: expected object');
        return <String, dynamic>{};
      }
      return map;
    } catch (error) {
      DebugConsole.warn('invalid JSON for $storageKey: $error');
      return <String, dynamic>{};
    }
  }

  Map<String, dynamic>? _asMap(Object? value) {
    if (value is Map<String, dynamic>) {
      return value;
    }
    if (value is Map) {
      return value.map<String, dynamic>(
        (dynamic key, dynamic value) => MapEntry<String, dynamic>(
          key.toString(),
          value,
        ),
      );
    }
    return null;
  }

  double? _asDouble(Object? value) {
    if (value is num) {
      return value.toDouble();
    }
    return null;
  }

  double _normalizeContactOutputVolume(Object? raw, String contactKey) {
    final double? parsed = _asDouble(raw);
    if (parsed == null) {
      return 0.0;
    }
    if (!parsed.isFinite ||
        parsed < _minContactOutputVolumeDb ||
        parsed > _maxContactOutputVolumeDb) {
      DebugConsole.warn(
        'invalid outputVolume for $contactKey: $raw; using 0.0',
      );
      return 0.0;
    }
    return parsed;
  }

  List<String> _dedupe(List<String> values) {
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

  void _safeNotifyListeners() {
    if (!_disposed) {
      notifyListeners();
    }
  }
}
