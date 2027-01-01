import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../../support/control_finders.dart';
import '../../home/support/layout_harness.dart';

/// The Add New chooser with enlarged text, opened the way users open it.
void main() {
  setUpAll(Harness.loadAppFont);

  const List<String> descriptions = <String>[
    'Call one person directly',
    'Group call with several peers',
  ];

  for (final double scale in <double>[1.3, 2.0]) {
    testWidgets('the chooser cards hold their text at ${scale}x text size',
        (WidgetTester tester) async {
      final Harness harness = await Harness.create();
      tester.binding.platformDispatcher.textScaleFactorTestValue = scale;
      addTearDown(
          tester.binding.platformDispatcher.clearTextScaleFactorTestValue);
      setCanvasSize(tester, const Size(1280, 800));
      await pumpApp(tester, harness);

      await tester.tap(find.bySemanticsLabel('Add contact or room'));
      await tester.pumpAndSettle();
      expect(find.text('Add New'), findsOneWidget);
      expect(tester.takeException(), isNull,
          reason: 'the chooser overflowed at ${scale}x');

      final List<Rect> cards = <Rect>[];
      for (final String description in descriptions) {
        final Rect card = tester.getRect(buttonOf(find.text(description)));
        final Rect text = tester.getRect(find.text(description));
        final String reason = '"$description" spills out of its card';
        expect(text.top, greaterThanOrEqualTo(card.top), reason: reason);
        expect(text.bottom, lessThanOrEqualTo(card.bottom), reason: reason);
        expect(text.left, greaterThanOrEqualTo(card.left), reason: reason);
        expect(text.right, lessThanOrEqualTo(card.right), reason: reason);
        cards.add(card);
      }
      expect(cards.first.height, cards.last.height,
          reason: 'the cards stay the same height side by side');
    });
  }
}
