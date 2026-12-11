import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/app_shell_harness.dart';
import '../../../widgets/home/support/layout_harness.dart';

const String _message = 'Ask Ada about Café Central tomorrow.';
const TargetPlatformVariant _mobile = TargetPlatformVariant(
    <TargetPlatform>{TargetPlatform.android, TargetPlatform.iOS});

Future<void> _pump(WidgetTester tester, Widget child,
    {required double top}) async {
  await pumpInShell(
    tester,
    Padding(
      padding: EdgeInsets.only(left: 24, top: top),
      child: Align(
        alignment: Alignment.topLeft,
        child: SizedBox(width: 340, child: child),
      ),
    ),
    size: const Size(400, 500),
  );
  await tester.pumpAndSettle();
}

Future<TestGesture> _dragHandle(WidgetTester tester, Offset handle) async {
  expect(find.byType(RawMagnifier), findsNothing);
  final TestGesture drag = await tester.startGesture(handle);
  await drag.moveBy(const Offset(32, 0));
  await tester.pump();
  await drag.moveBy(const Offset(26, 0));
  await tester.pump();
  return drag;
}

void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets('the field caret handle magnifies the line until release',
      (tester) async {
    final TextEditingController controller =
        TextEditingController(text: _message);
    addTearDown(controller.dispose);
    await _pump(tester, TpTextField(label: 'Message', controller: controller),
        top: 160);
    final RenderEditable render = tester
        .state<EditableTextState>(find.byType(EditableText))
        .renderEditable;
    final Rect caret =
        render.getLocalRectForCaret(const TextPosition(offset: 5));
    await tester.tapAt(render.localToGlobal(caret.center));
    await tester.pumpAndSettle();
    final TextSelection initial = controller.selection;
    expect(initial.isCollapsed, isTrue);
    final Offset handle = render.localToGlobal(
            render.getEndpointsForSelection(initial).single.point) +
        const Offset(0, 10);
    final TestGesture drag = await _dragHandle(tester, handle);
    expect(
        controller.selection.extentOffset, greaterThan(initial.extentOffset));
    final Finder lens = find.byType(RawMagnifier);
    expect(lens, findsOneWidget);
    final RawMagnifier magnifier = tester.widget(lens);
    expect(magnifier.magnificationScale, greaterThan(1));
    final Rect activeCaret =
        render.getLocalRectForCaret(controller.selection.extent);
    expect(tester.getCenter(lens) + magnifier.focalPointOffset,
        offsetMoreOrLessEquals(render.localToGlobal(activeCaret.center)));
    expect(tester.getRect(lens).bottom,
        lessThan(render.localToGlobal(caret.topCenter).dy));

    final double x = tester.getCenter(lens).dx;
    await drag.moveBy(const Offset(36, 0));
    await tester.pump();
    expect(tester.getCenter(lens).dx, greaterThan(x));
    await drag.up();
    await tester.pumpAndSettle();
    expect(lens, findsNothing);
  }, variant: _mobile);

  testWidgets('the message selection handle magnifies below a top-edge line',
      (tester) async {
    String? selected;
    await _pump(
        tester,
        TpSelectableText(_message,
            onSelectionChanged: (content) => selected = content?.plainText),
        top: 4);
    final RenderParagraph paragraph =
        tester.renderObject(find.byType(RichText));
    final int start = _message.indexOf('Café');
    final Rect word = paragraph
        .getBoxesForSelection(TextSelection(
            baseOffset: start, extentOffset: start + 'Café'.length))
        .single
        .toRect();
    await tester.longPressAt(paragraph.localToGlobal(word.center));
    await tester.pumpAndSettle();
    expect(selected, 'Café');

    final Finder region = find.byType(SelectableRegion);
    final Offset end = tester
        .state<SelectableRegionState>(region)
        .selectionEndpoints
        .last
        .point;
    final TestGesture drag = await _dragHandle(
        tester, tester.getTopLeft(region) + end + const Offset(7, 7));
    expect(selected, startsWith('Café '));
    final Finder lens = find.byType(RawMagnifier);
    expect(lens, findsOneWidget);
    expect(
        tester.getRect(lens).top, greaterThan(tester.getRect(region).bottom));

    await drag.up();
    await tester.pumpAndSettle();
    expect(lens, findsNothing);
  }, variant: _mobile);

  testWidgets('Linux touch selection never shows a magnifier', (tester) async {
    final TextEditingController controller =
        TextEditingController(text: _message);
    addTearDown(controller.dispose);
    await _pump(tester, TpTextField(controller: controller), top: 160);
    final RenderEditable render = tester
        .state<EditableTextState>(find.byType(EditableText))
        .renderEditable;
    final Rect caret =
        render.getLocalRectForCaret(const TextPosition(offset: 5));
    final TestGesture drag =
        await tester.startGesture(render.localToGlobal(caret.center));
    await tester.pump(kLongPressTimeout + const Duration(milliseconds: 1));
    expect(controller.selection.textInside(_message), 'Ada');
    expect(find.byType(RawMagnifier), findsNothing);
    await drag.moveBy(const Offset(85, 0));
    await tester.pump();
    expect(controller.selection.textInside(_message), startsWith('Ada about'));
    expect(find.byType(RawMagnifier), findsNothing);
    await drag.up();
    await tester.pumpAndSettle();
    expect(find.byType(RawMagnifier), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.linux));

  for (final double scale in <double>[2.0, 5.0]) {
    testWidgets('the lens shows the whole line at ${scale}x text size',
        (tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = scale;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final TextEditingController controller =
          TextEditingController(text: _message);
      addTearDown(controller.dispose);
      await _pump(tester, TpTextField(label: 'Message', controller: controller),
          top: 40);
      final RenderEditable render = tester
          .state<EditableTextState>(find.byType(EditableText))
          .renderEditable;
      final Rect caret =
          render.getLocalRectForCaret(const TextPosition(offset: 5));
      expect(caret.height, greaterThan(40),
          reason: 'the line is twice as tall');
      await tester.tapAt(render.localToGlobal(caret.center));
      await tester.pumpAndSettle();
      final Offset handle = render.localToGlobal(render
              .getEndpointsForSelection(controller.selection)
              .single
              .point) +
          const Offset(0, 10);
      final TestGesture drag = await _dragHandle(tester, handle);

      final RawMagnifier magnifier = tester.widget(find.byType(RawMagnifier));
      expect(magnifier.size.height,
          greaterThanOrEqualTo(caret.height * magnifier.magnificationScale),
          reason: 'the magnified line fits inside the lens');

      await drag.up();
    }, variant: _mobile);
  }

  testWidgets('the lens keeps its resting height at the default text size',
      (tester) async {
    final TextEditingController controller =
        TextEditingController(text: _message);
    addTearDown(controller.dispose);
    await _pump(tester, TpTextField(label: 'Message', controller: controller),
        top: 160);
    final RenderEditable render = tester
        .state<EditableTextState>(find.byType(EditableText))
        .renderEditable;
    final Rect caret =
        render.getLocalRectForCaret(const TextPosition(offset: 5));
    await tester.tapAt(render.localToGlobal(caret.center));
    await tester.pumpAndSettle();
    final Offset handle = render.localToGlobal(render
            .getEndpointsForSelection(controller.selection)
            .single
            .point) +
        const Offset(0, 10);
    final TestGesture drag = await _dragHandle(tester, handle);

    expect(tester.widget<RawMagnifier>(find.byType(RawMagnifier)).size,
        const Size(108, 44));

    await drag.up();
  }, variant: _mobile);
}
