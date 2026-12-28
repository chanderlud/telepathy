import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support.dart';

void main() {
  setUpAll(loadNunito);

  testWidgets('stands below its control, or above it at the bottom edge',
      (WidgetTester tester) async {
    for (final (Alignment place, bool below) in <(Alignment, bool)>[
      (Alignment.center, true),
      (Alignment.bottomCenter, false),
    ]) {
      await tester.pumpWidget(tpTestApp(
        home: Align(
          alignment: place,
          child: TpIconButton(
            tooltip: 'Copy Peer ID',
            onPressed: () {},
            icon: const TpIcon(TpIcons.copy),
          ),
        ),
      ));
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pumpAndSettle();

      final Rect control = tester.getRect(find.byType(TpIconButton));
      final Rect bubble = tester.getRect(find
          .ancestor(
              of: find.text('Copy Peer ID'),
              matching: find.byType(DecoratedBox))
          .first);
      if (below) {
        expect(bubble.top, closeTo(control.bottom + 6, 0.5));
      } else {
        expect(bubble.bottom, closeTo(control.top - 6, 0.5));
      }
      await tester.pumpWidget(const SizedBox());
      await tester.pumpAndSettle();
    }
  });
}
