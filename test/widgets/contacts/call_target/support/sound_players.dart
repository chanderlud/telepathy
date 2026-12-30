import 'dart:async';

import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';

class FakeArcHost implements ArcHost {
  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class FakeSoundHandle implements FlutterSoundHandle {
  int cancelCalls = 0;

  @override
  void cancel() {
    cancelCalls += 1;
  }

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class FakeSoundPlayer implements SoundPlayer {
  FakeSoundPlayer(this._handle);

  final FakeSoundHandle _handle;

  @override
  ArcHost host() => FakeArcHost();

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) async => _handle;

  @override
  Future<void> updateOutputDevice({String? deviceId}) async {}

  @override
  void updateOutputVolume({required double volume}) {}

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class ThrowingSoundPlayer implements SoundPlayer {
  ThrowingSoundPlayer(this.errorMessage);

  final String errorMessage;
  int playCalls = 0;

  @override
  ArcHost host() => FakeArcHost();

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) async {
    playCalls += 1;
    throw DartError(message: errorMessage);
  }

  @override
  Future<void> updateOutputDevice({String? deviceId}) async {}

  @override
  void updateOutputVolume({required double volume}) {}

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class ControlledSoundPlayer implements SoundPlayer {
  ControlledSoundPlayer(this._handle);

  final FakeSoundHandle _handle;
  final Completer<FlutterSoundHandle> _playCompleter =
      Completer<FlutterSoundHandle>();
  int playCalls = 0;

  @override
  ArcHost host() => FakeArcHost();

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) {
    playCalls += 1;
    return _playCompleter.future;
  }

  void complete() {
    if (!_playCompleter.isCompleted) {
      _playCompleter.complete(_handle);
    }
  }

  void completeError(DartError error) {
    if (!_playCompleter.isCompleted) {
      _playCompleter.completeError(error);
    }
  }

  @override
  Future<void> updateOutputDevice({String? deviceId}) async {}

  @override
  void updateOutputVolume({required double volume}) {}

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}
