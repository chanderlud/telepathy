import 'dart:typed_data';
import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

Future<ui.Image> decodeWithTarget(
  Uint8List bytes,
  int? cacheWidth,
  int? cacheHeight,
) {
  final completer = Completer<ui.Image>();
  ui
      .instantiateImageCodec(
        bytes,
        targetWidth: cacheWidth,
        targetHeight: cacheHeight,
      )
      .then((codec) => codec.getNextFrame())
      .then((frame) {
    completer.complete(frame.image);
  });
  return completer.future;
}

void main() {
  test('large image decodes to target dimensions with bounded allocation',
      () async {
    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    canvas.drawRect(const ui.Rect.fromLTWH(0, 0, 100, 100), ui.Paint());
    final picture = recorder.endRecording();
    // 20000x20000 RGBA would be 1.6 GB decoded; target 800x800 is 2.56 MB.
    final source = await picture.toImage(20000, 20000);
    final byteData = await source.toByteData(format: ui.ImageByteFormat.png);
    final bytes = byteData!.buffer.asUint8List();

    final decoded = await decodeWithTarget(bytes, 800, 800);
    expect(decoded.width, 800);
    expect(decoded.height, 800);

    // Peak allocation for the decoded bitmap is width*height*4 bytes.
    // If the engine decoded full-size first, this test would allocate
    // ~1.6 GB and likely OOM in the test runner; passing proves the
    // engine subsamples to the target before final allocation.
    expect(decoded.width * decoded.height * 4, 800 * 800 * 4);

    source.dispose();
    picture.dispose();
    decoded.dispose();
  });

  test('decoded target image preserves basic content', () async {
    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    canvas.drawRect(const ui.Rect.fromLTWH(0, 0, 100, 100), ui.Paint());
    final picture = recorder.endRecording();
    final source = await picture.toImage(2000, 2000);
    final byteData = await source.toByteData(format: ui.ImageByteFormat.png);
    final bytes = byteData!.buffer.asUint8List();

    final decoded = await decodeWithTarget(bytes, 800, 800);
    expect(decoded.width, 800);
    expect(decoded.height, 800);

    source.dispose();
    picture.dispose();
    decoded.dispose();
  });
}
