import 'dart:async';
import 'dart:convert';

import 'package:telepathy/controllers/profiles/profile_store.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/logging/frontend_errors.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';

typedef PeerIdDeriver = String Function({required List<int> key});

/// Reads and writes the records of one profile in the [ProfileStore]: its key,
/// its nickname, its contacts, its rooms, the peers it blocks and the volumes of
/// room members.
class ProfileRecords {
  ProfileRecords(this._store, {required PeerIdDeriver peerIdDeriver})
      : _peerIdDeriver = peerIdDeriver;

  static const String unnamedProfileNickname = 'Unnamed Profile';
  static const double minPeerVolume = -15.0;
  static const double maxPeerVolume = 15.0;

  /// Iroh SecretKey length. A profile whose stored keypair has another length
  /// is not loaded, because the backend could not switch to it.
  static const int identityKeyLength = 32;

  final ProfileStore _store;
  final PeerIdDeriver _peerIdDeriver;

  Future<Map<String, Contact>> loadContacts(String id) async {
    final Map<String, Contact> contacts = <String, Contact>{};
    final String? contactsStr = await _store.readStorage('$id-contacts');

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
    final String? roomStr = await _store.readStorage('$id-rooms');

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
    final String? encoded = await _store.readStorage('$id-blocked');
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

  Future<Map<String, double>> _loadMemberVolumes(String id) async {
    final String? encoded = await _store.readStorage('$id-memberVolumes');
    if (encoded == null || encoded.trim().isEmpty) {
      return <String, double>{};
    }

    return _decodeJsonMap(encoded, '$id-memberVolumes').map(
        (String peerId, dynamic volume) => MapEntry<String, double>(
            peerId, _normalizeContactOutputVolume(volume, peerId)));
  }

  Future<Profile?> loadProfile(String id) async {
    if (id.trim().isEmpty) {
      DebugConsole.warn('ignoring empty profile id');
      return null;
    }

    final String? keyStr = await _store.readStorage('$id-keypair');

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
        await _store.readStorage('$id-nickname') ?? unnamedProfileNickname;

    final Map<String, String?> blocked = await _loadBlocked(id);
    final Map<String, Contact> contacts = await loadContacts(id)
      ..removeWhere(
          (_, Contact contact) => blocked.containsKey(contact.peerId()));

    return Profile(
      id: id,
      nickname: nickname.trim().isEmpty ? unnamedProfileNickname : nickname,
      peerId: _peerIdDeriver(key: keyBytes),
      keypair: keyBytes,
      contacts: contacts,
      rooms: await loadRooms(id),
      blocked: blocked,
      memberVolumes: await _loadMemberVolumes(id),
    );
  }

  Future<void> saveBlocked(String profileId, Profile profile) async {
    await _store.writeStorage(
      key: '$profileId-blocked',
      value: jsonEncode(<String, Map<String, String?>>{
        for (final MapEntry<String, String?> entry in profile.blocked.entries)
          entry.key: <String, String?>{'nickname': entry.value},
      }),
    );
  }

  Future<void> saveMemberVolumes(String profileId, Profile profile) async {
    await _store.writeStorage(
      key: '$profileId-memberVolumes',
      value: jsonEncode(profile.memberVolumes),
    );
  }

  Future<void> saveContacts(String profileId, Profile profile) async {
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

    await _store.writeStorage(
      key: '$profileId-contacts',
      value: jsonEncode(contactsMap),
    );
  }

  Future<void> saveRooms(String profileId, Profile profile) async {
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

    await _store.writeStorage(
      key: '$profileId-rooms',
      value: jsonEncode(roomMap),
    );
  }

  Future<void> writeProfile(Profile profile) async {
    await _store.writeStorage(
      key: '${profile.id}-keypair',
      value: base64Encode(profile.keypair),
    );
    // Loading derives the peer ID from the key. It is still stored because
    // older versions skip a profile without one.
    await _store.writeStorage(
        key: '${profile.id}-peerId', value: profile.peerId);
    await _store.writeStorage(
        key: '${profile.id}-contacts', value: jsonEncode({}));
    await _store.writeStorage(
        key: '${profile.id}-rooms', value: jsonEncode({}));
    await _store.writeStorage(
        key: '${profile.id}-nickname', value: profile.nickname);
  }

  Future<void> deleteProfileStorage(String id) async {
    final List<String> keys = <String>[
      '$id-keypair',
      '$id-peerId',
      '$id-contacts',
      '$id-rooms',
      '$id-blocked',
      '$id-memberVolumes',
      '$id-nickname',
    ];
    Object? firstError;
    StackTrace? firstStackTrace;

    for (final String key in keys) {
      try {
        await _store.deleteStorage(key);
      } catch (error, stackTrace) {
        firstError ??= error;
        firstStackTrace ??= stackTrace;
      }
    }

    if (firstError != null) {
      Error.throwWithStackTrace(firstError, firstStackTrace!);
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
    if (!parsed.isFinite || parsed < minPeerVolume || parsed > maxPeerVolume) {
      DebugConsole.warn(
        'invalid outputVolume for $contactKey: $raw; using 0.0',
      );
      return 0.0;
    }
    return parsed;
  }
}
