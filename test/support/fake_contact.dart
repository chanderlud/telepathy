import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/types.dart';

/// Shared `Contact` fake for unit and widget tests. `Contact` is a
/// `RustOpaqueInterface` marker — the native bridge is not initialized in the
/// test harness, so production callers cannot construct one.
///
/// A real contact's id is a UUID that differs from its peer id. Pass [peerId]
/// where a test looks a contact up by peer, so a lookup by the wrong key fails.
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
  Future<PublicKey> getPeerId() async => FakePublicKey();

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

class FakePublicKey implements PublicKey {
  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}
