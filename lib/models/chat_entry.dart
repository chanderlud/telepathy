import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:telepathy/core/platform/io_shim.dart';

/// A message in the chat. Its attachment records belong to it alone, so a peer
/// that reuses a file name cannot change what another message shows.
class ChatEntry {
  ChatEntry({
    required this.text,
    required this.time,
    required this.sent,
    required this.attachments,
  });

  final String text;

  final String time;

  final bool sent;

  final List<ChatAttachment> attachments;
}

enum AttachmentState {
  /// Sent from this device, or received and saved on it.
  ready,

  /// Received and held in memory until the user saves or discards it.
  waiting,
  saving,

  /// Not kept, because too much from its sender was waiting already.
  refused,
  discarded,
  deleted,
}

/// A file attached to a message, as its row shows it.
class ChatAttachment {
  ChatAttachment(
    this.name, {
    this.file,
    this.size,
    this.data,
    this.senderId,
    this.state = AttachmentState.ready,
  });

  /// The name the file has on this device, or would have.
  String name;

  /// The file on this device, or null while there is none. On the web it only names
  /// the download that the browser took.
  File? file;

  /// In bytes, when known.
  final int? size;

  /// The content of a file that is not saved yet.
  Uint8List? data;

  /// The peer ID of the contact who sent a waiting file.
  final String? senderId;

  AttachmentState state;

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
