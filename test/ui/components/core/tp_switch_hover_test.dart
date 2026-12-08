import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support.dart';

/// The fill colors a switch paints, read from the rendered boxes rather
/// than from widget configuration.
Set<Color> _paintedColors(WidgetTester tester) => <Color>{
      for (final RenderDecoratedBox box
          in tester.renderObjectList<RenderDecoratedBox>(find.descendant(
              of: find.byType(TpSwitch), matching: find.byType(DecoratedBox))))
        if (box.decoration case final BoxDecoration decoration)
          if (decoration.color case final Color color) color,
    };

Future<TestGesture> _hover(WidgetTester tester, Offset over) async {
  final TestGesture mouse =
      await tester.createGesture(kind: PointerDeviceKind.mouse);
  addTearDown(mouse.removePointer);
  await mouse.addPointer(location: Offset.zero);
  await tester.pump();
  await mouse.moveTo(over);
  await tester.pumpAndSettle();
  return mouse;
}

/// Hover feedback: the Material switch this replaces darkened its thumb;
/// the design system tints the track, which must still be visible.
void main() {
  for (final bool selected in <bool>[false, true]) {
    testWidgets('a hovered switch tints its track (selected: $selected)',
        (WidgetTester tester) async {
      await tester.pumpWidget(tpTestApp(
        home: Center(
          child: TpSwitch(value: selected, onChanged: (bool _) {}),
        ),
      ));
      final Color hoverOverlay = TpThemeData.dark().colors.hoverOverlay;

      expect(_paintedColors(tester), isNot(contains(hoverOverlay)),
          reason: 'no tint without hover');

      final TestGesture mouse =
          await _hover(tester, tester.getCenter(find.byType(TpSwitch)));
      expect(_paintedColors(tester), contains(hoverOverlay));

      await mouse.moveTo(Offset.zero);
      await tester.pumpAndSettle();
      expect(_paintedColors(tester), isNot(contains(hoverOverlay)),
          reason: 'the tint leaves with the mouse');
    });
  }
}
