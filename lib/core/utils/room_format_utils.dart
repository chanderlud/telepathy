import 'dart:convert';

String serializeRoomDetails(String nickname, List<String> peerIds) {
  return jsonEncode(<String, Object?>{
    'nickname': nickname,
    'peerIds': peerIds,
  });
}

/// The longest text that is decoded, more than three times what the largest room
/// needs.
const int _maxRoomDetailsLength = 64 * 1024;

/// Returns null when [data] is malformed or larger than any room.
({String nickname, List<String> peerIds})? parseRoomDetails(String data) {
  if (data.length > _maxRoomDetailsLength) return null;
  try {
    final decoded = jsonDecode(data.trim());
    if (decoded is! Map) return null;

    final nickname = decoded['nickname'];
    final peerIds = decoded['peerIds'];

    if (nickname is! String) return null;
    if (peerIds is! List) return null;

    final parsedPeerIds = <String>[];
    for (final p in peerIds) {
      if (p is! String) return null;
      final trimmed = p.trim();
      if (trimmed.isEmpty) return null;
      parsedPeerIds.add(trimmed);
    }

    final trimmedNickname = nickname.trim();
    if (trimmedNickname.isEmpty) return null;
    if (parsedPeerIds.isEmpty) return null;

    return (nickname: trimmedNickname, peerIds: parsedPeerIds);
  } catch (_) {
    return null;
  }
}
