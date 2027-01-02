import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/controllers/profiles/profile_index.dart';
import 'package:telepathy/controllers/profiles/profile_records.dart';
import 'package:telepathy/controllers/profiles/profile_store.dart';
import 'package:telepathy/controllers/turn_queue.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/logging/frontend_errors.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/flutter/peer_ids.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:uuid/uuid.dart';

export 'package:telepathy/controllers/profiles/profile_records.dart'
    show PeerIdDeriver;

part 'profile_changes.dart';
part 'profiles_startup.dart';

typedef RoomHasher = String Function({required List<String> peers});

/// Injectable, like the other function types here, so the mock backend works
/// without the Rust bridge.
typedef ContactFactory = Contact Function(
    {required String nickname, required String peerId});

typedef PeerIdValidator = bool Function(String peerId);

class ProfilesController with ChangeNotifier {
  static const String _activeProfileKey = 'activeProfile';
  static const String _defaultProfileNickname = 'Default';

  /// The limits of [volumeOf] in decibels.
  static const double minPeerVolume = ProfileRecords.minPeerVolume;
  static const double maxPeerVolume = ProfileRecords.maxPeerVolume;

  /// The same as [ProfileRecords.identityKeyLength].
  static const int identityKeyLength = ProfileRecords.identityKeyLength;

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

  late final ProfileStore _store =
      ProfileStore(storage: storage, options: options);
  late final ProfileRecords _records =
      ProfileRecords(_store, peerIdDeriver: _peerIdDeriver);
  late final ProfileIndex _index = ProfileIndex(_store, _records);

  bool get isInitialized => _initialized;

  /// True when secure storage was unavailable at startup, so profiles,
  /// contacts, and rooms last only until the app quits.
  bool get isSessionOnly => _store.sessionOnly;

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
    _volumeChanges.dispose();
    super.dispose();
  }

  Future<void> init(List<String> args) {
    return _enqueue(() => _init(args));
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
      // The peer can be in the current room, which plays it at this volume.
      final double? volume = profile.memberVolumes.remove(contact.peerId());
      if (volume != null) {
        contact.setOutputVolume(decibel: volume);
        unawaited(_enqueueSave(() => _saveMemberVolumesFor(profile.id)));
      }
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

  final ValueNotifier<int> _volumeChanges = ValueNotifier<int>(0);

  /// Notifies when [volumeOf] changes. Dragging a slider changes it with every
  /// frame, which would rebuild too much as a change of this controller.
  Listenable get volumeChanges => _volumeChanges;

  /// How much louder than the output volume a contact or room member plays, in
  /// decibels.
  double volumeOf(String peerId) =>
      contactWithPeerId(peerId)?.outputVolume() ??
      _currentProfile().memberVolumes[peerId] ??
      0;

  /// Changes what [volumeOf] returns and what a call or room plays at once.
  /// [saveVolumeOf] keeps it for the next start.
  void setVolumeOf(String peerId, double decibel,
      {required Telepathy telepathy}) {
    final Contact? contact = contactWithPeerId(peerId);
    if (contact != null) {
      contact.setOutputVolume(decibel: decibel);
      telepathy.setContactOutputVolume(contact: contact);
    } else {
      _currentProfile().memberVolumes[peerId] = decibel;
      telepathy.setMemberOutputVolume(peerId: peerId, decibel: decibel);
    }
    _volumeChanges.value++;
  }

  Future<void> saveVolumeOf(String peerId, {required Telepathy telepathy}) {
    final Contact? contact = contactWithPeerId(peerId);
    if (contact != null) return saveContact(contact, telepathy: telepathy);
    final String profileId = _currentProfile().id;
    return _enqueueSave(() => _saveMemberVolumesFor(profileId));
  }

  /// Gives the backend the volumes of the members of [room] who are not
  /// contacts. It can still have those of another profile.
  void applyMemberVolumes(Room room, {required Telepathy telepathy}) {
    for (final String member in room.peerIds.map(canonicalPeerId)) {
      if (member == peerId || contactWithPeerId(member) != null) continue;
      telepathy.setMemberOutputVolume(
          peerId: member, decibel: volumeOf(member));
    }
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

  Future<void> removeProfile(String id, {required Telepathy telepathy}) {
    return _enqueue(() => _removeProfile(id, telepathy: telepathy));
  }

  /// Stores the new active profile and gives the backend its identity. Startup
  /// uses [_setActiveProfile], which leaves the backend alone.
  Future<void> switchActiveProfile(
    String id, {
    required Telepathy telepathy,
  }) {
    return _enqueue(() => _switchActiveProfile(id, telepathy: telepathy));
  }

  Future<Map<String, Contact>> loadContacts(String id) =>
      _records.loadContacts(id);

  Future<Map<String, Room>> loadRooms(String id) => _records.loadRooms(id);

  Future<void> _saveBlockedFor(String profileId) async {
    final Profile? profile = profiles[profileId];
    if (profile == null) {
      DebugConsole.warn('cannot save blocks for missing profile: $profileId');
      return;
    }

    await _records.saveBlocked(profileId, profile);
  }

  Future<void> _saveMemberVolumesFor(String profileId) async {
    final Profile? profile = profiles[profileId];
    if (profile == null) {
      DebugConsole.warn('cannot save volumes for missing profile: $profileId');
      return;
    }

    await _records.saveMemberVolumes(profileId, profile);
  }

  Future<void> _saveContactsFor(String profileId) async {
    final Profile? profile = profiles[profileId];
    if (profile == null) {
      DebugConsole.warn('cannot save contacts for missing profile: $profileId');
      return;
    }

    await _records.saveContacts(profileId, profile);
  }

  Future<void> _saveRoomsFor(String profileId) async {
    final Profile? profile = profiles[profileId];
    if (profile == null) {
      DebugConsole.warn('cannot save rooms for missing profile: $profileId');
      return;
    }

    await _records.saveRooms(profileId, profile);
  }

  Future<void> _persistProfileIds([List<String>? ids]) async {
    await _store.setStringListOption(
      ProfileIndex.profilesKey,
      ids ?? profiles.keys.toList(growable: false),
    );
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
        _enqueue(() => _store.setStringOption(_activeProfileKey, fallbackId)),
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

  void _safeNotifyListeners() {
    if (!_disposed) {
      notifyListeners();
    }
  }
}
