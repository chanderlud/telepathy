import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

const ui.Color subjectRed = ui.Color(0xFFD32F2F);
const ui.Color backgroundGreen = ui.Color(0xFF2E7D32);

/// A [width] x [height] PNG shaped like a photo with its subject in the
/// middle: the centred square is red and the bands left over on the long
/// side are green. A correct centre crop shows only red.
///
/// Uses the engine codecs, so a widget test must call it in runAsync.
Future<Uint8List> centredSubjectPng(int width, int height) async {
  final ui.PictureRecorder recorder = ui.PictureRecorder();
  final ui.Canvas canvas = ui.Canvas(recorder);
  canvas.drawRect(
    ui.Rect.fromLTWH(0, 0, width.toDouble(), height.toDouble()),
    ui.Paint()..color = backgroundGreen,
  );
  final double side = math.min(width, height).toDouble();
  canvas.drawRect(
    ui.Rect.fromLTWH((width - side) / 2, (height - side) / 2, side, side),
    ui.Paint()..color = subjectRed,
  );
  final ui.Picture picture = recorder.endRecording();
  final ui.Image image = await picture.toImage(width, height);
  picture.dispose();
  final ByteData png =
      (await image.toByteData(format: ui.ImageByteFormat.png))!;
  image.dispose();
  return png.buffer.asUint8List(png.offsetInBytes, png.lengthInBytes);
}

/// A decoded picture whose pixels a test can read.
class DecodedPicture {
  DecodedPicture._(this.width, this.height, this._rgba);

  final int width;
  final int height;
  final ByteData _rgba;

  /// The opaque color at ([x], [y]).
  ui.Color pixel(int x, int y) {
    final int offset = (y * width + x) * 4;
    return ui.Color.fromARGB(
      _rgba.getUint8(offset + 3),
      _rgba.getUint8(offset),
      _rgba.getUint8(offset + 1),
      _rgba.getUint8(offset + 2),
    );
  }

  /// Decodes [encoded] at its own size. Must run in runAsync in a widget
  /// test.
  static Future<DecodedPicture> decode(Uint8List encoded) async {
    final ui.Codec codec = await ui.instantiateImageCodec(encoded);
    final ui.Image image = (await codec.getNextFrame()).image;
    codec.dispose();
    final ByteData rgba =
        (await image.toByteData(format: ui.ImageByteFormat.rawRgba))!;
    final DecodedPicture decoded =
        DecodedPicture._(image.width, image.height, rgba);
    image.dispose();
    return decoded;
  }
}
