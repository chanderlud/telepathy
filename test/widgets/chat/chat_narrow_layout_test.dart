import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';

/// The narrow layout builds the chat tab only when it is first opened, so a
/// call that started earlier must still enable the chat it opens to.
void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets('chat opened after a direct call started is enabled',
      (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    harness.addContact(ada);
    setCanvasSize(tester, const Size(400, 800));
    await pumpApp(tester, harness);
    expect(find.text('Message'), findsNothing,
        reason: 'the chat tab has not been built yet');

    harness.startCallWith(ada);
    await tester.pump(const Duration(milliseconds: 300));

    await tester.tap(find.bySemanticsLabel('Chat'));
    await tester.pumpAndSettle();

    expect(find.text('Message'), findsOneWidget,
        reason: 'the composer shows its active hint');
    expect(find.text('Chat disabled'), findsNothing);
  });

  testWidgets('chat opened after the call ended is disabled again',
      (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    harness.addContact(ada);
    setCanvasSize(tester, const Size(400, 800));
    await pumpApp(tester, harness);

    harness.startCallWith(ada);
    await tester.pump(const Duration(milliseconds: 300));
    await tester.tap(find.bySemanticsLabel('Chat'));
    await tester.pumpAndSettle();
    expect(find.text('Message'), findsOneWidget);

    // Leave the chat tab, end the call while the chat page is not built,
    // then come back.
    await tester.tap(find.bySemanticsLabel('Call'));
    await tester.pumpAndSettle();
    harness.stateController.setActiveContact(null);
    harness.stateController.setStatus('Inactive');
    await tester.pump(const Duration(milliseconds: 300));
    await tester.tap(find.bySemanticsLabel('Chat'));
    await tester.pumpAndSettle();

    expect(find.text('Chat disabled'), findsOneWidget);
    expect(find.bySemanticsLabel('Attach file'), findsNothing);
    expect(find.bySemanticsLabel('Send message'), findsNothing);
  });
}
