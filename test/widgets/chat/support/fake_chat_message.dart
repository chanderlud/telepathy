import 'dart:typed_data';

import 'package:telepathy/core/rust/types.dart';

/// A chat message as the backend delivers it. [ChatMessage] is a Rust
/// opaque type that cannot be built without the native bridge.
class FakeChatMessage implements ChatMessage {
  FakeChatMessage({
    required String text,
    required String senderPeerId,
    required String time,
    List<(String, Uint8List)> attachments = const <(String, Uint8List)>[],
  })  : _text = text,
        _senderPeerId = senderPeerId,
        _time = time,
        // The Rust message copies its attachments, so later changes to the
        // caller's list do not reach the message.
        _attachments = List<(String, Uint8List)>.of(attachments);

  final String _text;
  final String _senderPeerId;
  final String _time;
  final List<(String, Uint8List)> _attachments;

  @override
  String get text => _text;

  @override
  String time() => _time;

  @override
  bool isSender({required String identity}) => identity == _senderPeerId;

  @override
  List<(String, Uint8List)> attachments() =>
      List<(String, Uint8List)>.of(_attachments);

  @override
  void clearAttachments() {
    // As in Rust: the names stay, the bytes are dropped.
    for (int i = 0; i < _attachments.length; i++) {
      _attachments[i] = (_attachments[i].$1, Uint8List(0));
    }
  }

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
