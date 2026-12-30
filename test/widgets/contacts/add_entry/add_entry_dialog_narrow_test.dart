import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../../support/fake_contact.dart';
import '../../home/support/layout_harness.dart';

/// The add-entry dialog on narrow windows: it must fit without overflow
/// down to small phone widths, opened the way users open it.
void main() {
  setUpAll(Harness.loadAppFont);

  for (final double width in <double>[420, 360]) {
    testWidgets('add room form fits a $width px wide window',
        (WidgetTester tester) async {
      final Harness harness = await Harness.create();
      for (final (String id, String name) in <(String, String)>[
        ('peer-ada', 'Ada Lovelace'),
        ('peer-grace', 'Grace Hopper'),
        ('peer-zoe', 'Zoë Østergaard-Lindqvist'),
      ]) {
        harness.addContact(FakeContact(id: id, contactNickname: name));
      }
      setCanvasSize(tester, Size(width, 860));
      await pumpApp(tester, harness);

      await tester.tap(find.bySemanticsLabel('Add contact or room'));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);

      await tester.tap(find.text('Room'));
      await tester.pumpAndSettle();
      expect(find.text('Add Room'), findsOneWidget);
      expect(tester.takeException(), isNull,
          reason: 'the add room form overflowed at $width px');

      // Every part of the form stays on screen.
      final Rect create = tester.getRect(find.text('Create Room'));
      expect(create.left, greaterThanOrEqualTo(0));
      expect(create.right, lessThanOrEqualTo(width));
    });

    testWidgets('add contact form fits a $width px wide window',
        (WidgetTester tester) async {
      final Harness harness = await Harness.create();
      setCanvasSize(tester, Size(width, 860));
      await pumpApp(tester, harness);

      await tester.tap(find.bySemanticsLabel('Add contact or room'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Contact'));
      await tester.pumpAndSettle();
      expect(find.text('Add Contact'), findsWidgets);
      expect(tester.takeException(), isNull,
          reason: 'the add contact form overflowed at $width px');
    });
  }
}
