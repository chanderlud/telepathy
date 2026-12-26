import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:telepathy/core/utils/io_shim.dart';

/// A message in the chat, with a record for each file attached to it. The
/// records live and die with the message, so a peer that reuses a file name
/// cannot change what another message shows. The row keeps its own copy of
/// the text and time, so the backend's message object is not held on screen.
class ChatEntry {
  ChatEntry({
    required this.text,
    required this.time,
    required this.sent,
    required this.attachments,
  });

  final String text;

  /// The time shown beside the message.
  final String time;

  /// Whether the local user sent it.
  final bool sent;

  final List<ChatAttachment> attachments;
}

/// A file attached to a message, as its row shows it.
class ChatAttachment {
  ChatAttachment(this.name, {this.file, this.notSaved = false});

  /// The name the file has on this device, or would have.
  String name;

  /// The file on this device, or null while there is none. On the web it only names
  /// the download that the browser took.
  File? file;

  /// Whether the app received the file but kept no copy of it.
  bool notSaved;

  /// The picture shown in place of the name.
  Image? preview;

  /// The size of the file that [preview] keeps in memory.
  int previewBytes = 0;

  /// Shows the name again. Flutter's image cache holds the file of a preview
  /// too, so it has to let go of it as well.
  void dropPreview() {
    final Image? dropped = preview;
    if (dropped == null) return;
    preview = null;
    unawaited(dropped.image.evict());
  }
}
