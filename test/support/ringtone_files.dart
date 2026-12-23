import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// Creates a scratch directory for the rest of the test and makes it the
/// platform's application support directory.
Directory useScratchSupportDirectory() {
  final Directory directory =
      Directory.systemTemp.createTempSync('tp-ringtone');
  addTearDown(() => directory.deleteSync(recursive: true));
  const MethodChannel channel =
      MethodChannel('plugins.flutter.io/path_provider');
  final TestDefaultBinaryMessenger messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(
      channel,
      (MethodCall call) async => call.method == 'getApplicationSupportDirectory'
          ? directory.path
          : null);
  addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
  return directory;
}

/// A mono 16-bit 16 kHz WAV holding [samples] of silence, 100 ms by default.
Uint8List silentWav({int samples = 1600}) {
  final int dataLength = 2 * samples;
  final ByteData header = ByteData(44)
    ..setUint32(4, 36 + dataLength, Endian.little)
    ..setUint32(16, 16, Endian.little)
    ..setUint16(20, 1, Endian.little)
    ..setUint16(22, 1, Endian.little)
    ..setUint32(24, 16000, Endian.little)
    ..setUint32(28, 32000, Endian.little)
    ..setUint16(32, 2, Endian.little)
    ..setUint16(34, 16, Endian.little)
    ..setUint32(40, dataLength, Endian.little);
  return Uint8List(44 + dataLength)
    ..setAll(0, header.buffer.asUint8List())
    ..setAll(0, 'RIFF'.codeUnits)
    ..setAll(8, 'WAVEfmt '.codeUnits)
    ..setAll(36, 'data'.codeUnits);
}
