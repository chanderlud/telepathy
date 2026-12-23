import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/utils/room_format_utils.dart';
import 'package:telepathy/models/room.dart';

/// A peer ID as the app writes it, 64 hexadecimal digits.
String _peerId(int member) => member.toRadixString(16).padLeft(64, '0');

void main() {
  test('the largest room with the longest name can be shared', () {
    final List<String> members = List.generate(Room.maxMembers, _peerId);
    // The control character takes the most room of any in JSON.
    final String name = 'R${'\u0001' * (Room.maxNameLength - 2)}m';

    final parsed = parseRoomDetails(serializeRoomDetails(name, members));

    expect(parsed?.nickname, name);
    expect(parsed?.peerIds, members);
  });

  // One member repeated passes the check on the number of different members, which comes
  // after the text has been decoded.
  test('room details far larger than any room are refused', () {
    final String details = serializeRoomDetails(
        'Kärnten-Runde', List.filled(100 * Room.maxMembers, _peerId(7)));

    expect(parseRoomDetails(details), isNull);
  });
}
