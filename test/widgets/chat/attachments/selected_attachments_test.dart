import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/widgets/chat/attachments/selected_attachments.dart';

import '../../../support/test_page.dart';
import '../../home/support/layout_harness.dart';

const String _budget = 'budget.pdf';
const String _photo = 'harbour.png';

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

  testWidgets('a press on the button of a file removes that file',
      (WidgetTester tester) async {
    await show(tester);

    await tester.tap(removeButton(_photo));

    expect(removed, <String>[_photo]);
  }, variant: TargetPlatformVariant.all());

  testWidgets('a screen reader removes a file', (WidgetTester tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    await show(tester);

    tester.semantics.tap(find.semantics.byLabel('Remove attachment $_photo'));

    expect(removed, <String>[_photo]);
    semantics.dispose();
  });

  testWidgets('the keyboard reaches the button of each file',
      (WidgetTester tester) async {
    await show(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);

    expect(removed, <String>[_photo]);
  });
}
