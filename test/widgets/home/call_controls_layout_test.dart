import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/screens/home/home_page.dart';
import 'package:telepathy/widgets/call/call_controls.dart';

import '../../support/control_finders.dart';
import '../../support/fake_contact.dart';
import 'support/layout_harness.dart';

/// The bottom control bar must stay inside the canvas at any height.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(Harness.loadAppFont);

  void expectBottomBarVisible(WidgetTester tester, Size canvas) {
    final buttons = find.descendant(
      of: find.byType(CallControls),
      matching: findSemanticsOwner(
        (data) => data.flagsCollection.isButton,
        description: 'button',
      ),
    );
    expect(buttons, findsWidgets);
    for (var i = 0; i < buttons.evaluate().length; i++) {
      final rect = tester.getRect(buttons.at(i));
      expect(rect.bottom, lessThanOrEqualTo(canvas.height),
          reason: 'control bar clipped by the window bottom');
      expect(rect.top, greaterThanOrEqualTo(0));
    }
  }

  testWidgets(
      'case 2: medium height narrow layout keeps the bottom bar '
      'inside the canvas', (WidgetTester tester) async {
    final harness = await Harness.create();
    harness
        .addContact(FakeContact(id: 'c1', contactNickname: 'Default Profile'));
    harness.addContact(FakeContact(id: 'c2', contactNickname: 'Profile 3'));

    setCanvasSize(tester, const Size(605, 892));
    await pumpApp(tester, harness);

    expectBottomBarVisible(tester, const Size(605, 892));
    final Rect appRect = tester.getRect(find.byType(HomePage));
    expect(appRect.bottom, lessThanOrEqualTo(892));
  });

  testWidgets(
      'compact height narrow layout with an active call does not '
      'overflow', (WidgetTester tester) async {
    final harness = await Harness.create();
    final contact = FakeContact(id: 'c1', contactNickname: 'Profile 3');
    harness.addContact(contact);
    harness.startCallWith(contact);

    setCanvasSize(tester, const Size(605, 600));
    await pumpApp(tester, harness);

    expectBottomBarVisible(tester, const Size(605, 600));
  });

  testWidgets(
      'case 2c: short narrow layout at the width breakpoint does '
      'not overflow', (WidgetTester tester) async {
    // The padded width picks the narrow layout here, while MediaQuery still
    // reports a wide window.
    final harness = await Harness.create();
    final contact = FakeContact(id: 'c1', contactNickname: 'Profile 3');
    harness.addContact(contact);
    harness.startCallWith(contact);

    setCanvasSize(tester, const Size(620, 400));
    await pumpApp(tester, harness);

    expectBottomBarVisible(tester, const Size(620, 400));
  });

  // Regular window sizes in both branches, including heights just above
  // and below the compact breakpoint where the panel is tightest.
  for (final Size canvas in const <Size>[
    Size(400, 800),
    Size(600, 690),
    Size(605, 600),
    Size(605, 560),
    Size(1280, 720),
    Size(1280, 690),
    Size(1280, 600),
  ]) {
    testWidgets(
        'sliders fit without scrolling at '
        '${canvas.width.toInt()}x${canvas.height.toInt()}',
        (WidgetTester tester) async {
      final harness = await Harness.create();
      final contact = FakeContact(id: 'c1', contactNickname: 'Profile 3');
      harness.addContact(contact);
      harness.startCallWith(contact);

      setCanvasSize(tester, canvas);
      await pumpApp(tester, harness);

      final ScrollableState scrollable = tester.state(find.descendant(
          of: find.byType(CallControls), matching: find.byType(Scrollable)));
      expect(scrollable.position.maxScrollExtent, 0,
          reason: 'the slider section scrolls at a regular window size');
      expectBottomBarVisible(tester, canvas);
    });
  }

  testWidgets(
      'very short heights make the sliders scroll instead of '
      'clipping the bar', (WidgetTester tester) async {
    final harness = await Harness.create();
    harness
        .addContact(FakeContact(id: 'c1', contactNickname: 'Default Profile'));

    setCanvasSize(tester, const Size(605, 500));
    await pumpApp(tester, harness);

    expect(
        find.descendant(
            of: find.byType(CallControls),
            matching: find.byType(SingleChildScrollView)),
        findsOneWidget,
        reason: 'the slider section must be scrollable as a fallback');
    expectBottomBarVisible(tester, const Size(605, 500));
  });
}
