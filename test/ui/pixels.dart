import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

/// What the test view shows, one pixel per logical pixel.
class Pixels {
  Pixels._(this._bytes, this._width);

  final ByteData _bytes;
  final int _width;

  /// Renders the view that [tester] pumped.
  static Future<Pixels> of(WidgetTester tester) async {
    final OffsetLayer layer =
        tester.binding.renderViews.single.debugLayer! as OffsetLayer;
    final Size size = tester.view.physicalSize / tester.view.devicePixelRatio;
    return (await tester.runAsync(() async {
      final ui.Image image = await layer.toImage(
          Offset.zero & tester.view.physicalSize,
          pixelRatio: 1 / tester.view.devicePixelRatio);
      final ByteData bytes = (await image.toByteData())!;
      image.dispose();
      return Pixels._(bytes, size.width.ceil());
    }))!;
  }

  Color at(Offset position) {
    final int index = (position.dy.floor() * _width + position.dx.floor()) * 4;
    return Color.fromARGB(_bytes.getUint8(index + 3), _bytes.getUint8(index),
        _bytes.getUint8(index + 1), _bytes.getUint8(index + 2));
  }
}

/// Matches a rendered color that differs from [expected] by no more than
/// [tolerance] of 255 in any channel, which leaves room for antialiasing.
Matcher looksLike(Color expected, {int tolerance = 6}) =>
    predicate<Color>((Color actual) {
      bool near(double a, double b) => (a - b).abs() * 255 <= tolerance;
      return near(actual.r, expected.r) &&
          near(actual.g, expected.g) &&
          near(actual.b, expected.b);
    }, 'looks like $expected');
