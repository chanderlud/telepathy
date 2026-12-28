import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';

import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';

void main() {
  /// The nicknames of the contact rows, from the top of the list down.
  List<String> shownOrder(WidgetTester tester) {
    final List<ContactWidget> rows = tester
        .widgetList<ContactWidget>(find.byType(ContactWidget))
        .toList()
      ..sort((ContactWidget a, ContactWidget b) => tester
          .getTopLeft(find.byWidget(a))
          .dy
          .compareTo(tester.getTopLeft(find.byWidget(b)).dy));
    return <String>[
      for (final ContactWidget row in rows) row.contact.nickname()
    ];
  }

  Future<Harness> open(WidgetTester tester, List<String> nicknames) async {
    final Harness harness = await Harness.create();
    for (final String nickname in nicknames) {
      harness.addContact(
          FakeContact(id: 'peer-$nickname', contactNickname: nickname));
    }
    setCanvasSize(tester, const Size(1280, 800));
    await pumpApp(tester, harness);
    return harness;
  }

  testWidgets('contacts that are online come first, by name',
      (WidgetTester tester) async {
    final Harness harness =
        await open(tester, <String>['Zoë', 'Bashir', 'Amélie']);
    expect(shownOrder(tester), <String>['Amélie', 'Bashir', 'Zoë']);

    // Two sessions never share an address, so the statuses are not equal.
    harness.stateController.updateSession((
      'peer-Zoë',
      const SessionStatus.connected(
          relayed: false, remoteAddress: '203.0.113.7:41000'),
    ));
    harness.stateController
        .updateSession(('peer-Bashir', const SessionStatus.connecting()));
    harness.stateController.updateSession((
      'peer-Amélie',
      const SessionStatus.connected(
          relayed: true, remoteAddress: '198.51.100.20:443'),
    ));
    await tester.pump();

    expect(shownOrder(tester), <String>['Amélie', 'Zoë', 'Bashir']);
  });

  testWidgets('a contact that is connecting comes before the offline ones',
      (WidgetTester tester) async {
    final Harness harness =
        await open(tester, <String>['Amélie', 'Bashir', 'Zoë']);
    harness.stateController
        .updateSession(('peer-Zoë', const SessionStatus.connecting()));
    harness.stateController
        .updateSession(('peer-Amélie', const SessionStatus.inactive()));
    await tester.pump();

    expect(shownOrder(tester), <String>['Zoë', 'Amélie', 'Bashir']);
  });

  testWidgets('offline contacts are in one group, by name',
      (WidgetTester tester) async {
    final Harness harness =
        await open(tester, <String>['Yusuf', 'Chloé', 'Ngozi']);
    harness.stateController
        .updateSession(('peer-Yusuf', const SessionStatus.inactive()));
    harness.stateController
        .updateSession(('peer-Ngozi', const SessionStatus.inactive()));
    await tester.pump();

    expect(shownOrder(tester), <String>['Chloé', 'Ngozi', 'Yusuf']);
  });

  testWidgets('capital letters make no difference to the order',
      (WidgetTester tester) async {
    await open(tester, <String>['Zoë', 'ada', 'Bashir']);

    expect(shownOrder(tester), <String>['ada', 'Bashir', 'Zoë']);
  });

  testWidgets('a contact that is added shows without a change of any session',
      (WidgetTester tester) async {
    final Harness harness = await open(tester, <String>['Amélie', 'Zoë']);

    harness.profilesController
        .addContact('Bashir', 'peer-Bashir', telepathy: harness.telepathy);
    await tester.pump();

    expect(shownOrder(tester), <String>['Amélie', 'Bashir', 'Zoë']);
  });

  testWidgets('a rename moves the contact to its new place',
      (WidgetTester tester) async {
    final Harness harness = await open(tester, <String>['Amélie', 'Bashir']);
    expect(shownOrder(tester), <String>['Amélie', 'Bashir']);

    harness.profilesController.contacts.remove('peer-Amélie');
    harness.addContact(
        FakeContact(id: 'peer-Amélie', contactNickname: 'Zoë (was Amélie)'));
    harness.stateController
        .updateSession(('peer-unrelated', const SessionStatus.connecting()));
    await tester.pump();

    expect(shownOrder(tester), <String>['Bashir', 'Zoë (was Amélie)']);
  });
}
