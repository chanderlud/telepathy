import 'dart:typed_data';

import 'package:telepathy/models/room.dart';
import 'package:telepathy/core/rust/types.dart';

class Profile {
  final String id;
  final String nickname;
  final String peerId;
  final List<int> keypair;
  final Map<String, Contact> contacts;
  final Map<String, Room> rooms;

  /// PNG pictures the user chose for contacts, keyed by contact id. Read
  /// and change them through ProfilesController, which saves each one.
  final Map<String, Uint8List> contactPictures;

  Profile({
    required this.id,
    required this.nickname,
    required this.peerId,
    required this.keypair,
    required this.contacts,
    required this.rooms,
    Map<String, Uint8List>? contactPictures,
  }) : contactPictures = contactPictures ?? <String, Uint8List>{};
}
