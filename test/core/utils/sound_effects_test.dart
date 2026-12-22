import 'dart:io';

import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/sound_effects.dart';

import '../../support/scripted_backend.dart';

/// Rejects [unplayable] the way the Rust player reports a malformed file, and
/// records every file it was asked to play.
class _SelectiveSoundPlayer extends RecordingSoundPlayer {
  _SelectiveSoundPlayer(super.handle, {this.unplayable});

  final List<int>? unplayable;
  final List<List<int>> requested = <List<int>>[];

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) {
    requested.add(bytes);
    if (listEquals(bytes, unplayable)) {
      throw const DartError(
        message: 'audio file error: SEA codec error: invalid SEA file',
      );
    }
    return super.play(bytes: bytes);
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const List<int> customRingtone = <int>[0x73, 0x65, 0x61, 0x63, 1];
  final List<int> defaultRingtone =
      File('assets/sounds/incoming.sea').readAsBytesSync();
  late RecordingSoundHandle handle;

  setUp(() => handle = RecordingSoundHandle());

  test('a rejected custom ringtone falls back to the default sound', () async {
    final _SelectiveSoundPlayer player =
        _SelectiveSoundPlayer(handle, unplayable: customRingtone);
    final int logCount = console.logs.length;
    addTearDown(() => console.logs.removeRange(logCount, console.logs.length));

    final FlutterSoundHandle? playing = await playIncomingRingtone(
      player: player,
      customRingtone: customRingtone,
    );

    expect(player.requested, <List<int>>[customRingtone, defaultRingtone]);
    expect(playing, same(handle),
        reason: 'the prompt needs the handle to stop the default sound');
    expect(console.logs.last.message, contains('invalid SEA file'));
  });

  test('a playable custom ringtone plays alone', () async {
    final _SelectiveSoundPlayer player = _SelectiveSoundPlayer(handle);

    final FlutterSoundHandle? playing = await playIncomingRingtone(
      player: player,
      customRingtone: customRingtone,
    );

    expect(player.requested, <List<int>>[customRingtone]);
    expect(playing, same(handle));
  });

  test('a call without a custom ringtone plays the default sound', () async {
    final _SelectiveSoundPlayer player = _SelectiveSoundPlayer(handle);

    await playIncomingRingtone(player: player, customRingtone: null);

    expect(player.requested, <List<int>>[defaultRingtone]);
  });
}
