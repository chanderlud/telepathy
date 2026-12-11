import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/layout_harness.dart';

/// The Contacts header holds its title and the add button in one row. With
/// enlarged text the title must get the height it needs instead of being
/// squeezed into the header's resting height.
void main() {
  setUpAll(Harness.loadAppFont);

  for (final (double scale, Size size) in const <(double, Size)>[
    (2.0, Size(1280, 800)),
    (2.0, Size(400, 800)),
    (1.3, Size(400, 800)),
  ]) {
    final String label =
        'the Contacts heading keeps its full height at ${scale}x text size '
        'in a ${size.width.toInt()} px window';
    testWidgets(label, (WidgetTester tester) async {
      final Harness harness = await Harness.create();
      tester.platformDispatcher.textScaleFactorTestValue = scale;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      setCanvasSize(tester, size);
      await pumpApp(tester, harness);

      expect(tester.takeException(), isNull);
      final RenderParagraph heading =
          tester.renderObject<RenderParagraph>(find.text('Contacts'));
      final double needed = heading.getMaxIntrinsicHeight(double.infinity);
      expect(heading.size.height, greaterThanOrEqualTo(needed - 0.01),
          reason: 'the heading is squeezed into a shorter box and clipped');
    });
  }
}
