import 'dart:convert';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/utils/contact_picture.dart';

import '../../support/test_pictures.dart';

/// The PNG file signature.
const List<int> _pngSignature = <int>[137, 80, 78, 71, 13, 10, 26, 10];

/// Whether [actual] is within a small rounding distance of [expected].
Matcher _closeToColor(ui.Color expected) => predicate<ui.Color>(
      (ui.Color actual) =>
          (actual.r - expected.r).abs() < 0.04 &&
          (actual.g - expected.g).abs() < 0.04 &&
          (actual.b - expected.b).abs() < 0.04,
      'close to $expected',
    );

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('prepareContactPicture', () {
    test('a wide photo keeps its centre square, scaled down to 128 px',
        () async {
      final Uint8List photo = await centredSubjectPng(1600, 900);

      final Uint8List prepared = await prepareContactPicture(photo);

      expect(prepared.take(8), _pngSignature);
      final DecodedPicture decoded = await DecodedPicture.decode(prepared);
      expect((decoded.width, decoded.height), (128, 128));
      // A squash or an off-centre crop would bring green into the edges.
      for (final (int x, int y) in <(int, int)>[
        (2, 64),
        (125, 64),
        (64, 2),
        (64, 125),
        (64, 64),
      ]) {
        expect(decoded.pixel(x, y), _closeToColor(subjectRed),
            reason: 'pixel ($x, $y)');
      }
    });

    test('a small tall picture is cropped and enlarged to 128 px', () async {
      final Uint8List photo = await centredSubjectPng(60, 180);

      final DecodedPicture decoded =
          await DecodedPicture.decode(await prepareContactPicture(photo));

      expect((decoded.width, decoded.height), (128, 128));
      expect(decoded.pixel(64, 6), _closeToColor(subjectRed));
      expect(decoded.pixel(64, 121), _closeToColor(subjectRed));
    });

    test('an empty file is refused', () async {
      await expectLater(
        prepareContactPicture(Uint8List(0)),
        throwsA(isA<ContactPictureException>()
            .having((e) => e.message, 'message', 'The file is empty.')),
      );
    });

    test('a file over 20 MB is refused before decoding', () async {
      final Uint8List photo = await centredSubjectPng(64, 64);
      final Uint8List oversized = Uint8List(maxContactPictureFileBytes + 1)
        ..setAll(0, photo);

      await expectLater(
        prepareContactPicture(oversized),
        throwsA(same(ContactPictureException.tooLarge)),
      );
    });

    test('a document or a truncated image is refused as unreadable', () async {
      final Uint8List photo = await centredSubjectPng(400, 300);
      for (final Uint8List bytes in <Uint8List>[
        Uint8List.fromList(utf8.encode('%PDF-1.7\n% Rechnung für Jürgen\n')),
        Uint8List.sublistView(photo, 0, photo.length ~/ 3),
      ]) {
        await expectLater(
          prepareContactPicture(bytes),
          throwsA(isA<ContactPictureException>().having((e) => e.message,
              'message', 'Telepathy could not read that file as a picture.')),
        );
      }
    });
  });
}
