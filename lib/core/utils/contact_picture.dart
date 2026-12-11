import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

/// Side length in pixels of a stored contact picture. Avatars show at up to
/// 72 logical pixels, so this stays sharp at 1.75x and keeps each stored
/// PNG to a few tens of kilobytes in secure storage.
const int contactPictureSize = 128;

/// The largest file accepted as a contact picture. Phone photos fit well
/// within it; anything bigger is refused before it is decoded.
const int maxContactPictureFileBytes = 20 * 1024 * 1024;

/// Why a picked file could not become a contact picture. [message] is
/// written for the person who picked the file.
class ContactPictureException implements Exception {
  const ContactPictureException(this.message);

  /// The file is bigger than [maxContactPictureFileBytes].
  static const ContactPictureException tooLarge = ContactPictureException(
      'The file is larger than 20 MB. Choose a smaller picture.');

  final String message;

  @override
  String toString() => 'ContactPictureException: $message';
}

/// Turns an encoded image (PNG, JPEG, GIF, WebP, BMP, ...) into the PNG
/// stored for a contact: the largest centered square, scaled to
/// [contactPictureSize] pixels. An animated image keeps its first frame.
///
/// Throws [ContactPictureException] when the bytes are empty, too large or
/// not an image the engine can decode.
Future<Uint8List> prepareContactPicture(Uint8List encoded) async {
  if (encoded.isEmpty) {
    throw const ContactPictureException('The file is empty.');
  }
  if (encoded.length > maxContactPictureFileBytes) {
    throw ContactPictureException.tooLarge;
  }

  const ContactPictureException unreadable = ContactPictureException(
      'Telepathy could not read that file as a picture.');

  final ui.ImmutableBuffer buffer =
      await ui.ImmutableBuffer.fromUint8List(encoded);
  ui.ImageDescriptor? descriptor;
  ui.Codec? codec;
  ui.Image? source;
  try {
    try {
      descriptor = await ui.ImageDescriptor.encoded(buffer);
      // Decode no larger than needed: the shorter side still covers the
      // square, so the crop below only ever scales down.
      final double scale = math.min(
          1.0,
          contactPictureSize /
              math.min(descriptor.width, descriptor.height).toDouble());
      codec = await descriptor.instantiateCodec(
        targetWidth: math.max(1, (descriptor.width * scale).round()),
        targetHeight: math.max(1, (descriptor.height * scale).round()),
      );
      source = (await codec.getNextFrame()).image;
    } catch (_) {
      throw unreadable;
    }

    final double side = math.min(source.width, source.height).toDouble();
    final ui.Rect crop = ui.Rect.fromLTWH(
        (source.width - side) / 2, (source.height - side) / 2, side, side);
    const double size = contactPictureSize + 0.0;
    final ui.PictureRecorder recorder = ui.PictureRecorder();
    ui.Canvas(recorder).drawImageRect(
      source,
      crop,
      const ui.Rect.fromLTWH(0, 0, size, size),
      ui.Paint()..filterQuality = ui.FilterQuality.medium,
    );
    final ui.Picture picture = recorder.endRecording();
    final ui.Image square =
        await picture.toImage(contactPictureSize, contactPictureSize);
    picture.dispose();
    try {
      final ByteData? png =
          await square.toByteData(format: ui.ImageByteFormat.png);
      if (png == null) throw unreadable;
      return png.buffer.asUint8List(png.offsetInBytes, png.lengthInBytes);
    } finally {
      square.dispose();
    }
  } finally {
    source?.dispose();
    codec?.dispose();
    descriptor?.dispose();
    buffer.dispose();
  }
}
