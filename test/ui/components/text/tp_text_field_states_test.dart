import 'dart:ui' show PointerDeviceKind;

import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/control_finders.dart';
import '../../pixels.dart';
import '../../support.dart';

final TargetPlatformVariant _desktop =
    TargetPlatformVariant.only(TargetPlatform.linux);
final TargetPlatformVariant _android =
    TargetPlatformVariant.only(TargetPlatform.android);

void main() {
  setUpAll(loadNunito);

  Future<void> show(WidgetTester tester, Widget field) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(600, 400);
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
        tpTestApp(home: Center(child: SizedBox(width: 300, child: field))));
    await tester.pumpAndSettle();
  }

  EditableTextState editable(WidgetTester tester) =>
      tester.state<EditableTextState>(find.byType(EditableText));

  /// Whether the label sits in the outline instead of inside the field.
  bool labelFloats(WidgetTester tester) =>
      tester.getTopLeft(find.text('Name')).dy <
      tester.getTopLeft(find.byType(TpTextField)).dy + 2;

  testWidgets('a field follows a controller that replaces its own',
      (WidgetTester tester) async {
    final TextEditingController first = TextEditingController(text: 'Zoë');
    final TextEditingController second = TextEditingController();
    addTearDown(first.dispose);
    addTearDown(second.dispose);

    await show(tester, const TpTextField(label: 'Name'));
    await tester.enterText(find.byType(EditableText), 'typed');
    await show(tester, TpTextField(label: 'Name', controller: first));
    FocusManager.instance.primaryFocus?.unfocus();
    await tester.pumpAndSettle();
    expect(editable(tester).textEditingValue.text, 'Zoë');
    expect(labelFloats(tester), isTrue);

    await show(tester, TpTextField(label: 'Name', controller: second));
    expect(labelFloats(tester), isFalse, reason: 'the new text is empty');
    second.text = 'Łukasz';
    await tester.pumpAndSettle();
    expect(labelFloats(tester), isTrue);
    second.clear();
    await tester.pumpAndSettle();
    expect(labelFloats(tester), isFalse);
    first.clear();
    expect(tester.binding.hasScheduledFrame, isFalse,
        reason: 'the replaced controller is let go of');

    // Back to a controller of its own, and then to a given one again.
    await show(tester, const TpTextField(label: 'Name'));
    await tester.enterText(find.byType(EditableText), 'own');
    await tester.pumpAndSettle();
    expect(labelFloats(tester), isTrue);
    await show(tester, TpTextField(label: 'Name', controller: second));
    await show(tester, const TpTextField(label: 'Name'));
    expect(editable(tester).textEditingValue.text, isEmpty);
  });

  testWidgets('a field follows a focus node that replaces its own',
      (WidgetTester tester) async {
    final FocusNode first = FocusNode();
    final FocusNode second = FocusNode();
    addTearDown(first.dispose);
    addTearDown(second.dispose);

    await show(tester, const TpTextField(label: 'Name'));
    await show(tester, TpTextField(label: 'Name', focusNode: first));
    first.requestFocus();
    await tester.pumpAndSettle();
    expect(labelFloats(tester), isTrue);
    first.unfocus();
    await tester.pumpAndSettle();
    expect(labelFloats(tester), isFalse);

    await show(tester, TpTextField(label: 'Name', focusNode: second));
    second.requestFocus();
    await tester.pumpAndSettle();
    expect(labelFloats(tester), isTrue);

    await show(tester, const TpTextField(label: 'Name'));
    await tester.tap(find.byType(TpTextField));
    await tester.pumpAndSettle();
    expect(labelFloats(tester), isTrue);
    await show(tester, TpTextField(label: 'Name', focusNode: second));
    await show(tester, const TpTextField(label: 'Name'));
    expect(tester.takeException(), isNull);
  });

  testWidgets('the hint shows where nothing else says what to type',
      (WidgetTester tester) async {
    bool hintShows() =>
        tester
            .widget<AnimatedOpacity>(find.ancestor(
                of: find.text('https://relay.example'),
                matching: find.byType(AnimatedOpacity)))
            .opacity >
        0;
    const String hint = 'https://relay.example';

    await show(tester, const TpTextField(label: 'Name', hint: hint));
    expect(hintShows(), isFalse, reason: 'the label rests in its place');
    await tester.tap(find.byType(TpTextField));
    await tester.pumpAndSettle();
    expect(hintShows(), isTrue);
    await tester.enterText(find.byType(EditableText), 'x');
    await tester.pumpAndSettle();
    expect(hintShows(), isFalse);

    for (final Widget field in <Widget>[
      const TpTextField(key: ValueKey<int>(1), hint: hint),
      const TpTextField.bare(key: ValueKey<int>(2), hint: hint),
    ]) {
      await show(tester, field);
      FocusManager.instance.primaryFocus?.unfocus();
      await tester.pumpAndSettle();
      expect(hintShows(), isTrue);
    }
  });

  testWidgets('a label rests where the first line will be written',
      (WidgetTester tester) async {
    for (final int lines in <int>[1, 4]) {
      await show(tester, TpTextField(label: 'Name', maxLines: lines));

      final Rect text = tester.getRect(find.byType(EditableText));
      final double line = text.height / lines;
      expect(tester.getCenter(find.text('Name')).dy,
          closeTo(text.top + line / 2, 1),
          reason: '$lines lines');
      await tester.pumpWidget(const SizedBox());
    }
  }, variant: _desktop);

  testWidgets('a floating label sits on the outline and inside the field',
      (WidgetTester tester) async {
    for (final String label in <String>['Name', 'Bind addresses, ' * 6]) {
      final TextEditingController text = TextEditingController(text: '::1');
      addTearDown(text.dispose);
      await show(tester, TpTextField(label: label, controller: text));

      final Rect field = tester.getRect(find.byType(TpTextField));
      final Rect floating = tester.getRect(find.text(label));
      expect(floating.center.dy, closeTo(field.top + 0.5, 0.5));
      expect(floating.left, field.left + 14);
      expect(floating.right, lessThanOrEqualTo(field.right - 13));
      await tester.pumpWidget(const SizedBox());
    }
  }, variant: _desktop);

  testWidgets('hover shows on a field until it is disabled or focused',
      (WidgetTester tester) async {
    final TpColors colors = TpThemeData.dark().colors;
    await show(tester, const TpTextField(label: 'Name'));
    final Offset spot = tester.getCenter(find.byType(TpTextField));
    Future<Color> fill() async =>
        (await Pixels.of(tester)).at(spot + const Offset(60, 0));
    final Matcher lit = looksLike(
        Color.alphaBlend(colors.hoverOverlay, colors.bgRaised),
        tolerance: 2);
    final Matcher plain = looksLike(colors.bgRaised, tolerance: 2);
    expect(await fill(), plain);

    final TestGesture mouse =
        await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: spot);
    addTearDown(mouse.removePointer);
    await tester.pumpAndSettle();
    expect(await fill(), lit);

    await show(tester, const TpTextField(label: 'Name', enabled: false));
    expect(await fill(), plain);
    await mouse.moveTo(Offset.zero);
    await mouse.moveTo(spot);
    await show(tester, const TpTextField(label: 'Name'));
    expect(await fill(), plain,
        reason: 'the mouse came while the field was disabled');

    await mouse.moveTo(Offset.zero);
    await mouse.moveTo(spot);
    await tester.pumpAndSettle();
    expect(await fill(), lit);
    await mouse.down(spot);
    await mouse.up();
    await tester.pumpAndSettle();
    expect(await fill(), plain, reason: 'a focused field shows its outline');
  }, variant: _desktop);

  testWidgets('a screen reader can put the cursor at the end of a field',
      (WidgetTester tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    final TextEditingController controller =
        TextEditingController(text: 'Zoë Müller');
    addTearDown(controller.dispose);
    await show(tester, TpTextField(label: 'Name', controller: controller));
    expect(controller.selection.isValid, isFalse);

    tester.semantics.tap(find.semantics.byLabel('Name'));
    await tester.pumpAndSettle();
    expect(controller.selection,
        const TextSelection.collapsed(offset: 'Zoë Müller'.length));
    expect(tester.testTextInput.isVisible, isTrue);

    controller.selection = const TextSelection.collapsed(offset: 3);
    tester.semantics.tap(find.semantics.byLabel('Name'));
    await tester.pumpAndSettle();
    expect(controller.selection.baseOffset, 3,
        reason: 'a cursor that is set stays where it is');

    await show(tester, const TpTextField(label: 'Name', enabled: false));
    expect(
        semanticsLabelled('Name'),
        isSemantics(
            hasEnabledState: true, isEnabled: false, hasTapAction: false));
    semantics.dispose();
  });

  testWidgets('touch handles come with a touch and go with the keyboard',
      (WidgetTester tester) async {
    final TextEditingController controller =
        TextEditingController(text: 'Zoë Müller');
    addTearDown(controller.dispose);
    await show(tester, TpTextField(label: 'Name', controller: controller));
    bool handles() => editable(tester).widget.showSelectionHandles;
    final Offset text =
        tester.getTopLeft(find.byType(EditableText)) + const Offset(8, 8);

    await tester.tapAt(text);
    await tester.pumpAndSettle();
    expect(handles(), isTrue);
    editable(tester).userUpdateTextEditingValue(
        controller.value
            .copyWith(selection: const TextSelection.collapsed(offset: 1)),
        SelectionChangedCause.keyboard);
    await tester.pumpAndSettle();
    expect(handles(), isFalse);

    await tester.longPressAt(text);
    await tester.pumpAndSettle();
    expect(handles(), isTrue);
    expect(find.byType(TpTextSelectionToolbar), findsOneWidget);

    await show(tester, TpTextField(key: UniqueKey(), label: 'Name'));
    await tester.tapAt(text);
    await tester.pumpAndSettle();
    expect(handles(), isFalse, reason: 'there is nothing to select');
  }, variant: _android);

  testWidgets('touch handles hang below the text and the menu stands above',
      (WidgetTester tester) async {
    final TextEditingController controller = TextEditingController(text: 'Zoë');
    addTearDown(controller.dispose);
    await show(tester, TpTextField(label: 'Name', controller: controller));
    final Rect text = tester.getRect(find.byType(EditableText));
    await tester.longPressAt(text.centerLeft + const Offset(8, 0));
    await tester.pumpAndSettle();
    expect(controller.selection,
        const TextSelection(baseOffset: 0, extentOffset: 3));

    final RenderEditable render = editable(tester).renderEditable;
    final List<Offset> ends = <Offset>[
      for (final TextSelectionPoint end
          in render.getEndpointsForSelection(controller.selection))
        render.localToGlobal(end.point),
    ];
    final Pixels pixels = await Pixels.of(tester);
    final Color accent = TpThemeData.dark().colors.accent;
    // Each handle is 22 px wide, outside the selection, with its point on it.
    expect(pixels.at(ends.first + const Offset(-11, 11)), looksLike(accent));
    expect(pixels.at(ends.first + const Offset(-2, 2)), looksLike(accent));
    expect(pixels.at(ends.last + const Offset(11, 11)), looksLike(accent));
    expect(pixels.at(ends.last + const Offset(2, 2)), looksLike(accent));

    final Rect menu = tester.getRect(find.byType(TpMenuPanel));
    expect(menu.bottom,
        closeTo(ends.first.dy - render.preferredLineHeight - 8, 2));
  }, variant: _android);

  testWidgets('a tap on the cursor handle opens and closes the edit menu',
      (WidgetTester tester) async {
    final TextEditingController controller =
        TextEditingController(text: 'Zoë Müller');
    addTearDown(controller.dispose);
    await show(tester, TpTextField(label: 'Name', controller: controller));
    await tester.tapAt(
        tester.getTopLeft(find.byType(EditableText)) + const Offset(30, 8));
    await tester.pumpAndSettle();
    expect(find.byType(TpTextSelectionToolbar), findsNothing);

    editable(tester).widget.onSelectionHandleTapped!();
    await tester.pumpAndSettle();
    expect(find.byType(TpTextSelectionToolbar), findsOneWidget);
    editable(tester).widget.onSelectionHandleTapped!();
    await tester.pumpAndSettle();
    expect(find.byType(TpTextSelectionToolbar), findsNothing);

    controller.selection = const TextSelection(baseOffset: 0, extentOffset: 3);
    editable(tester).widget.onSelectionHandleTapped!();
    await tester.pumpAndSettle();
    expect(find.byType(TpTextSelectionToolbar), findsNothing,
        reason: 'the handles of a selection are for dragging');
  }, variant: _android);

  testWidgets('dragging with the mouse closes the edit menu',
      (WidgetTester tester) async {
    final TextEditingController controller =
        TextEditingController(text: 'Zoë Müller');
    addTearDown(controller.dispose);
    await show(tester, TpTextField(label: 'Name', controller: controller));
    final Offset text =
        tester.getTopLeft(find.byType(EditableText)) + const Offset(2, 8);
    await tester.tapAt(text, kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();
    editable(tester).showToolbar();
    await tester.pumpAndSettle();
    expect(find.byType(TpTextSelectionToolbar), findsOneWidget);

    editable(tester).userUpdateTextEditingValue(
        controller.value.copyWith(
            selection: const TextSelection(baseOffset: 0, extentOffset: 2)),
        SelectionChangedCause.drag);
    await tester.pumpAndSettle();

    expect(find.byType(TpTextSelectionToolbar), findsNothing);
  }, variant: _desktop);

  testWidgets('a password field has one line, whatever it is told',
      (WidgetTester tester) async {
    await show(
        tester, const TpTextField(label: 'Name', maxLines: 4, minLines: 3));
    final double tall = tester.getSize(find.byType(TpTextField)).height;
    await show(
        tester,
        const TpTextField(
            label: 'Name', maxLines: 4, minLines: 3, obscureText: true));

    expect(editable(tester).widget.maxLines, 1);
    expect(tester.getSize(find.byType(TpTextField)).height, 48);
    expect(tall, greaterThan(48));
  });
}
