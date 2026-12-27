import 'package:telepathy/models/room.dart';
import 'package:telepathy/core/rust/types.dart';

class Profile {
  final String id;
  final String nickname;
  final String peerId;
  final List<int> keypair;
  final Map<String, Contact> contacts;
  final Map<String, Room> rooms;

  /// The nickname each blocked peer had, by Peer ID. Null for one that was not a
  /// contact.
  final Map<String, String?> blocked;

  Profile({
    required this.id,
    required this.nickname,
    required this.peerId,
    required this.keypair,
    required this.contacts,
    required this.rooms,
    required this.blocked,
  });
}
