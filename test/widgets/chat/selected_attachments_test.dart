import 'dart:typed_data';
import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/widgets/chat/selected_attachments.dart';

import '../../support/test_page.dart';
import '../home/support/layout_harness.dart';

const String _budget = 'budget-1766966400000.pdf';
const String _photo = 'harbour-1766966400000.png';

void main() {
  setUpAll(Harness.loadAppFont);

  late List<String> removed;

  Future<void> show(WidgetTester tester) {
    removed = <String>[];
    return pumpPageInShell(
      tester,
      Align(
        alignment: Alignment.topLeft,
        child: SelectedAttachments(
          attachments: <DraftAttachment>[
            (_budget, Uint8List(1), file: null),
            (_photo, Uint8List(1), file: null),
          ],
          onRemove: removed.add,
        ),
      ),
      bundle: SvgAwareAssetBundle(),
    );
  }

  Finder removeButton(String name) =>
      find.bySemanticsLabel('Remove attachment $name');

  testWidgets('a file can be removed where there is no mouse',
      (WidgetTester tester) async {
    await show(tester);

    await tester.tap(removeButton(_photo));

    expect(removed, <String>[_photo]);
    expect(removeButton(_budget), findsOneWidget);
  },
      variant: const TargetPlatformVariant(
          <TargetPlatform>{TargetPlatform.android, TargetPlatform.iOS}));

  testWidgets('the mouse brings up the button of the file under it',
      (WidgetTester tester) async {
    await show(tester);
    expect(removeButton(_budget), findsNothing);
    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: tester.getCenter(find.text(_budget)));
    addTearDown(mouse.removePointer);
    await tester.pumpAndSettle();
    expect(removeButton(_budget), findsOneWidget);
    expect(removeButton(_photo), findsNothing);

    final Offset button = tester.getCenter(removeButton(_budget));
    await mouse.moveTo(button);
    await mouse.down(button);
    await mouse.up();
    expect(removed, <String>[_budget]);

    await mouse.moveTo(const Offset(5, 500));
    await tester.pumpAndSettle();
    expect(removeButton(_budget), findsNothing);
  }, variant: TargetPlatformVariant.desktop());
}
