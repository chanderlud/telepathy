import 'dart:typed_data';

import 'package:telepathy/core/rust/types.dart';

/// A chat message as the backend delivers it, from [peerId] in the call
/// [callId], by default the first one. The real
/// `ReceivedChat` is plain data, so no fake is needed.
ReceivedChat receivedChat({
  required String text,
  int callId = 1,
  String peerId = 'peer-ada',
  String time = '09:41',
  List<(String, Uint8List)> attachments = const <(String, Uint8List)>[],
}) =>
    ReceivedChat(
      callId: callId,
      peerId: peerId,
      text: text,
      time: time,
      attachments: <ChatFile>[
        for (final (String name, Uint8List data) in attachments)
          ChatFile(name: name, data: data),
      ],
    );
