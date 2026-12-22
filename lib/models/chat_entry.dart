import 'package:flutter/widgets.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/io_shim.dart';

/// A message in the chat, with a record for each file attached to it. The
/// records live and die with the message, so a peer that reuses a file name
/// cannot change what another message shows.
class ChatEntry {
  ChatEntry(this.message, this.attachments);

  final ChatMessage message;
  final List<ChatAttachment> attachments;
}

/// A file attached to a message, as its row shows it.
class ChatAttachment {
  ChatAttachment(this.name, {this.file, this.notSaved = false});

  /// The name the file has on this device, or would have.
  String name;

  /// The file on this device, or null while there is none.
  File? file;

  /// Whether the app received the file but kept no copy of it.
  bool notSaved;

  /// The picture shown in place of the name.
  Image? preview;
}
