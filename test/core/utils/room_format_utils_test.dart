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

  test('details are read with the space around them and their values removed',
      () {
    final parsed = parseRoomDetails(
        '\n  {"nickname": "  Kärnten-Runde 🏔 ", "peerIds": [" ${_peerId(1)}  ", "${_peerId(2)}"]}  \n');

    expect(parsed?.nickname, 'Kärnten-Runde 🏔');
    expect(parsed?.peerIds, <String>[_peerId(1), _peerId(2)]);
  });

  test(
      'text of exactly the largest size is read, and one character more is not',
      () {
    final String details = serializeRoomDetails('Kärnten-Runde', [_peerId(7)]);
    final String largest = details.padRight(64 * 1024);

    expect(parseRoomDetails(largest)?.nickname, 'Kärnten-Runde');
    expect(parseRoomDetails('$largest '), isNull);
  });

  test('text that is not the details of a room is refused', () {
    final String member = _peerId(7);
    const String name = '"nickname": "Kärnten-Runde"';
    final Map<String, String> refused = <String, String>{
      'not JSON': 'Kärnten-Runde: $member',
      'a list': '["Kärnten-Runde", "$member"]',
      'a name that is a number': '{"nickname": 7, "peerIds": ["$member"]}',
      'no name': '{"peerIds": ["$member"]}',
      'a blank name': '{"nickname": " \\t ", "peerIds": ["$member"]}',
      'members that are text': '{$name, "peerIds": "$member"}',
      'no members': '{$name}',
      'an empty list of members': '{$name, "peerIds": []}',
      'a member that is a number': '{$name, "peerIds": ["$member", 7]}',
      'a blank member': '{$name, "peerIds": ["$member", "  "]}',
    };

    for (final MapEntry(key: what, value: text) in refused.entries) {
      expect(parseRoomDetails(text), isNull, reason: what);
    }
  });
}
