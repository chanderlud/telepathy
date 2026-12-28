import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/contacts_list.dart';

import '../../support/control_finders.dart';
import '../../support/fake_contact.dart';
import 'support/layout_harness.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(Harness.loadAppFont);

  /// Measures the contacts list viewport and each rendered contact row.
  /// Returns (listViewHeight, [rowHeights]).
  (double, List<double>) measureList(WidgetTester tester) {
    final listRect = tester.getRect(find.byType(ListView).first);
    final rowHeights = tester
        .elementList(find.byType(ContactWidget))
        .map((e) => tester.getRect(find.byWidget(e.widget)).height)
        .toList();
    return (listRect.height, rowHeights);
  }

  testWidgets(
      'the session manager is named, and offers a restart once it failed',
      (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final Finder restart = find.bySemanticsLabel('Restart session manager');
    setCanvasSize(tester, const Size(1280, 800));
    harness.stateController.setSessionManager(ManagerState.active);
    await pumpApp(tester, harness);
    expect(find.text('Session Manager'), findsOneWidget);
    expect(restart, findsNothing);

    harness.stateController.setSessionManager(ManagerState.failed);
    await tester.pump();
    expect(find.text('Session Manager'), findsOneWidget);
    expect(restart, findsOneWidget);
  });

  testWidgets(
      'wide compact height shows 3 rows that exactly fill the '
      'viewport (no fat rows)', (WidgetTester tester) async {
    // The compact flag alone would pick two rows here, although three fit.
    final harness = await Harness.create();
    harness.addContact(FakeContact(id: 'c1', contactNickname: 'Profile 3'));
    harness
        .addContact(FakeContact(id: 'c2', contactNickname: 'Default Profile'));
    harness.addContact(FakeContact(id: 'c3', contactNickname: 'Contact Four'));

    setCanvasSize(tester, const Size(1002, 620));
    await pumpApp(tester, harness);

    final (listHeight, rowHeights) = measureList(tester);
    expect(rowHeights.length, 3,
        reason: '3 contacts should be rendered in the viewport');
    for (final height in rowHeights) {
      expect(height * 3, closeTo(listHeight, 1.0),
          reason: 'rows must be exactly 1/3 of the viewport, not stretched');
    }
  });

  testWidgets(
      'narrow compact height shows exactly 2 rows filling the '
      'viewport', (WidgetTester tester) async {
    final harness = await Harness.create();
    harness.addContact(FakeContact(id: 'c1', contactNickname: 'Profile 3'));
    harness
        .addContact(FakeContact(id: 'c2', contactNickname: 'Default Profile'));
    harness.addContact(FakeContact(id: 'c3', contactNickname: 'Contact Four'));

    setCanvasSize(tester, const Size(605, 600));
    await pumpApp(tester, harness);

    final (listHeight, rowHeights) = measureList(tester);
    expect(rowHeights.length, 2);
    for (final height in rowHeights) {
      expect(height * 2, closeTo(listHeight, 1.0),
          reason: 'rows must be exactly 1/2 of the viewport');
    }
  });

  testWidgets('tall narrow layout shows 3 rows with no clipping',
      (WidgetTester tester) async {
    // A floored itemExtent would clip the third row.
    final harness = await Harness.create();
    harness.addContact(FakeContact(id: 'c1', contactNickname: 'Profile 3'));
    harness
        .addContact(FakeContact(id: 'c2', contactNickname: 'Default Profile'));
    harness.addContact(FakeContact(id: 'c3', contactNickname: 'Contact Four'));

    setCanvasSize(tester, const Size(605, 892));
    await pumpApp(tester, harness);

    final (listHeight, rowHeights) = measureList(tester);
    expect(rowHeights.length, 3);
    for (final height in rowHeights) {
      expect(height * 3, closeTo(listHeight, 1.0),
          reason: 'rows must be exactly 1/3 of the viewport');
    }
  });

  testWidgets(
      'connecting spinner keeps its size at the narrow layout '
      'breakpoint', (WidgetTester tester) async {
    // At 620 px the padded width picks the narrow layout, while MediaQuery
    // still reports a wide window.
    final harness = await Harness.create();
    final contact = FakeContact(id: 'c1', contactNickname: 'Profile 3');
    harness.addContact(contact);
    harness
        .addContact(FakeContact(id: 'c2', contactNickname: 'Default Profile'));
    harness.stateController
        .updateSession((contact.peerId(), const SessionStatus.connecting()));

    setCanvasSize(tester, const Size(620, 800));
    await pumpApp(tester, harness);

    final spinner = find.byType(TpSpinner);
    expect(spinner, findsOneWidget);
    // The spinner's label merges into the row, which announces it.
    expect(tester.getSemantics(spinner).label, contains('Connecting'));
    for (final element in tester.elementList(spinner)) {
      expect(tester.getSize(find.byWidget(element.widget)), const Size(20, 20),
          reason: 'the session spinner must not be squished');
    }
  });

  testWidgets(
      'semi-narrow two-column layout with an active call does not '
      'overflow and keeps buttons flush right', (WidgetTester tester) async {
    final harness = await Harness.create();
    final contact = FakeContact(id: 'contact-1', contactNickname: 'Profile 2');
    harness.addContact(contact);
    harness.addRoom(
        Room(id: 'room-1', peerIds: const ['p1'], nickname: 'test room'));
    harness.stateController.updateSession((
      contact.peerId(),
      const SessionStatus.connected(relayed: true, remoteAddress: 'usw1-1'),
    ));
    harness.startCallWith(contact);

    setCanvasSize(tester, const Size(807, 910));
    await pumpApp(tester, harness);

    expectRowButtonsFlushRight(tester);
  });

  testWidgets(
      'tightest two-column width with a failed session manager does '
      'not overflow and collapses the pill label', (WidgetTester tester) async {
    final harness = await Harness.create();
    final contact = FakeContact(
        id: 'contact-1', contactNickname: 'A Very Long Profile Nickname');
    harness.addContact(contact);
    harness.stateController.updateSession((
      contact.peerId(),
      const SessionStatus.connected(
          relayed: true, remoteAddress: 'a-quite-long-relay-address-1'),
    ));
    harness.startCallWith(contact);
    harness.stateController.setSessionManager(ManagerState.failed);

    // The default flutter_test font has wider metrics than the bundled UI
    // font; 700px here exercises the same stress as ~660px in the app.
    setCanvasSize(tester, const Size(700, 900));
    await pumpApp(tester, harness);

    expect(find.text('Session Manager'), findsNothing,
        reason: 'the pill must drop its label before it can overflow');
    expectRowButtonsFlushRight(tester);
  });

  testWidgets('enlarged text keeps long contact content inside its row',
      (WidgetTester tester) async {
    final harness = await Harness.create();
    final contact = FakeContact(
      id: 'contact-1',
      contactNickname:
          'A long contact nickname that must ellipsize before controls move',
    );
    harness.addContact(contact);
    harness.stateController.updateSession((
      contact.peerId(),
      const SessionStatus.connected(
        relayed: true,
        remoteAddress: 'a-relay-address-that-must-also-ellipsize',
      ),
    ));
    harness.startCallWith(contact);

    tester.binding.platformDispatcher.textScaleFactorTestValue = 1.3;
    addTearDown(
        tester.binding.platformDispatcher.clearTextScaleFactorTestValue);
    setCanvasSize(tester, const Size(807, 910));
    await pumpApp(tester, harness);

    expect(find.text('Contacts'), findsOneWidget);
    expectRowButtonsFlushRight(tester);
    expect(tester.takeException(), isNull);
  });
}

/// The expected gap is card padding 12 + item margin 6 + item padding 10 = 28.
void expectRowButtonsFlushRight(WidgetTester tester) {
  final cardRight = tester.getRect(find.byType(ContactsList)).right;
  final buttons = buttonOf(find.bySemanticsLabel('End call icon'));
  expect(buttons, findsWidgets);
  for (var i = 0; i < buttons.evaluate().length; i++) {
    final buttonRect = tester.getRect(buttons.at(i));
    expect(cardRight - 28 - buttonRect.right, lessThanOrEqualTo(1.5),
        reason: 'row buttons must not float mid-row');
  }
}
