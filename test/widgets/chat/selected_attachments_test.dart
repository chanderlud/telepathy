import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/services.dart';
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

  /// Whether the button to remove [name] can be seen.
  bool buttonShows(WidgetTester tester, String name) =>
      tester
          .widget<Opacity>(find.ancestor(
              of: removeButton(name), matching: find.byType(Opacity)))
          .opacity ==
      1;

  testWidgets('a file can be removed where there is no mouse',
      (WidgetTester tester) async {
    await show(tester);
    expect(buttonShows(tester, _photo), isTrue);

    await tester.tap(removeButton(_photo));

    expect(removed, <String>[_photo]);
    expect(removeButton(_budget), findsOneWidget);
  },
      variant: const TargetPlatformVariant(
          <TargetPlatform>{TargetPlatform.android, TargetPlatform.iOS}));

  testWidgets('the mouse brings up the button of the file under it',
      (WidgetTester tester) async {
    await show(tester);
    expect(buttonShows(tester, _budget), isFalse);
    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: tester.getCenter(find.text(_budget)));
    addTearDown(mouse.removePointer);
    await tester.pumpAndSettle();
    expect(buttonShows(tester, _budget), isTrue);
    expect(buttonShows(tester, _photo), isFalse);

    final Offset button = tester.getCenter(removeButton(_budget));
    await mouse.moveTo(button);
    await mouse.down(button);
    await mouse.up();
    expect(removed, <String>[_budget]);

    await mouse.moveTo(const Offset(5, 500));
    await tester.pumpAndSettle();
    expect(buttonShows(tester, _budget), isFalse);
  }, variant: TargetPlatformVariant.desktop());

  testWidgets('a tap on a file whose button is hidden only shows the button',
      (WidgetTester tester) async {
    await show(tester);

    // A touch screen on a desktop sends no hover before it.
    await tester.tapAt(tester.getCenter(removeButton(_photo)));
    await tester.pumpAndSettle();
    expect(removed, isEmpty);
    expect(buttonShows(tester, _photo), isTrue);
    expect(buttonShows(tester, _budget), isFalse);

    await tester.tapAt(tester.getCenter(removeButton(_photo)));
    expect(removed, <String>[_photo]);
  }, variant: TargetPlatformVariant.desktop());

  testWidgets('a screen reader removes a file whose button is hidden',
      (WidgetTester tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    await show(tester);
    expect(buttonShows(tester, _photo), isFalse);

    tester.semantics.tap(find.semantics.byLabel('Remove attachment $_photo'));

    expect(removed, <String>[_photo]);
    semantics.dispose();
  }, variant: TargetPlatformVariant.desktop());

  testWidgets('the keyboard reaches the button of each file, which then shows',
      (WidgetTester tester) async {
    await show(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pumpAndSettle();
    expect(buttonShows(tester, _budget), isFalse);
    expect(buttonShows(tester, _photo), isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);

    expect(removed, <String>[_photo]);
  }, variant: TargetPlatformVariant.desktop());
}
