import 'package:telepathy/core/rust/types.dart';

/// Stands in for the Rust-backed [Contact]. A real contact's id differs from
/// its peer id, so pass [peerId] where a test looks a contact up by peer.
class FakeContact implements Contact {
  FakeContact({
    required String id,
    required String contactNickname,
    String? peerId,
  })  : _id = id,
        _peerId = peerId ?? id,
        _contactNickname = contactNickname;

  final String _id;
  final String _peerId;
  final String _contactNickname;

  @override
  String id() => _id;

  @override
  String nickname() => _contactNickname;

  @override
  double outputVolume() => 0.0;

  @override
  String peerId() => _peerId;

  @override
  Contact pubClone() => this;

  @override
  void setNickname({required String nickname}) {}

  @override
  void setOutputVolume({required double decibel}) {}

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}
