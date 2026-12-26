import 'package:telepathy/core/rust/flutter/utils.dart';
import 'package:telepathy/core/utils/room_format_utils.dart';

class Room {
  /// The most members a room can have, counting the local user. The Rust core
  /// refuses to join a larger one.
  static const int maxMembers = 256;

  /// The longest name the room form accepts.
  static const int maxNameLength = 256;

  late String id;
  late List<String> peerIds;
  late String nickname;

  /// The members in the call now. A member who reconnects joins again before the old
  /// connection leaves, so this holds each of them once.
  final Set<String> online = {};

  Room({
    required this.id,
    required this.peerIds,
    required this.nickname,
  });

  // Deserialize (from JSON)
  factory Room.fromJson(Map<String, dynamic> json) {
    List<String> peers = List<String>.from(json['peerIds']);

    return Room(
      id: roomHash(peers: peers),
      peerIds: peers,
      nickname: json['nickname'],
    );
  }

  // Serialize (to JSON)
  Map<String, dynamic> toJson() {
    return {
      'peerIds': peerIds,
      'nickname': nickname,
    };
  }

  String toShareableFormat() {
    return serializeRoomDetails(nickname, peerIds);
  }
}
