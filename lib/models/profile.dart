import 'package:telepathy/models/room.dart';
import 'package:telepathy/core/types.dart';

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

  /// The volumes in decibels of room members who are not contacts, by Peer ID.
  /// A contact holds its own.
  final Map<String, double> memberVolumes;

  Profile({
    required this.id,
    required this.nickname,
    required this.peerId,
    required this.keypair,
    required this.contacts,
    required this.rooms,
    required this.blocked,
    required this.memberVolumes,
  });
}
