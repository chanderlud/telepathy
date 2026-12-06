import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/screens/settings/sections/overlay/color_picker_dialog.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../support/app_shell_harness.dart';
import '../../../../support/control_finders.dart';

/// The overlay's default translucent background, as stored in its config.
const Color _overlayBackground = Color(0xCC1E1E2E);

void main() {
  testWidgets('shows the current color and reports hex edits',
      (WidgetTester tester) async {
    final List<Color> picked = <Color>[];
    await _pumpOpener(tester, picked.add);

    await tester.tap(buttonOf(find.text('Change')));
    await tester.pumpAndSettle();

    expect(find.text('Pick a color'), findsOneWidget);
    final TpColorPicker picker =
        tester.widget<TpColorPicker>(find.byType(TpColorPicker));
    expect(picker.pickerColor, _overlayBackground);
    expect(find.text('#CC1E1E2E'), findsOneWidget,
        reason: 'the hex field starts at the current color, alpha included');

    await tester.enterText(find.byType(EditableText), '#805538E5');
    await tester.pump();
    expect(picked.last, const Color(0x805538E5));

    // A half-typed value is not reported as a color.
    final int reported = picked.length;
    await tester.enterText(find.byType(EditableText), '#80553');
    await tester.pump();
    expect(picked, hasLength(reported));

    await tester.tap(buttonOf(find.text('Close')));
    await tester.pumpAndSettle();
    expect(find.text('Pick a color'), findsNothing);
    expect(picked.last, const Color(0x805538E5),
        reason: 'closing keeps the last picked color');
  });

  testWidgets('Escape and the barrier close the dialog without a change',
      (WidgetTester tester) async {
    final List<Color> picked = <Color>[];
    await _pumpOpener(tester, picked.add);

    await tester.tap(buttonOf(find.text('Change')));
    await tester.pumpAndSettle();
    expect(find.text('Pick a color'), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(find.text('Pick a color'), findsNothing);

    await tester.tap(buttonOf(find.text('Change')));
    await tester.pumpAndSettle();
    await tester.tapAt(const Offset(4, 4));
    await tester.pumpAndSettle();
    expect(find.text('Pick a color'), findsNothing);

    expect(picked, isEmpty);
  });
}

Future<void> _pumpOpener(WidgetTester tester, ValueChanged<Color> onColor) {
  return pumpInShell(
    tester,
    Builder(
      builder: (BuildContext context) => Center(
        child: TpButton(
          label: 'Change',
          onPressed: () => colorPicker(context, onColor, _overlayBackground),
        ),
      ),
    ),
    size: const Size(1280, 800),
  );
}
