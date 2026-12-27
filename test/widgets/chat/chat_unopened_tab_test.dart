import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/screens/home/home_page.dart';
import 'package:telepathy/widgets/chat/chat_widget.dart';

import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';
import 'support/received_chat.dart';

/// The narrow layout builds its chat tab only when it is first opened. A
/// conversation that arrives during a call whose chat tab was never opened
/// must not come back when the tab opens during a later call.
void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets(
      'a conversation from a call whose chat tab never opened does not '
      'resurface', (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    final FakeContact grace =
        FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');
    harness.addContact(ada);
    harness.addContact(grace);
    setCanvasSize(tester, const Size(400, 800));
    await pumpApp(tester, harness);

    final ChatStateController chat =
        tester.element(find.byType(HomePage)).read<ChatStateController>();

    harness.startCallWith(ada);
    await tester.pump(const Duration(milliseconds: 300));
    unawaited(chat.messageReceived(receivedChat(
        text: 'written to Ada alone',
        peerId: 'layout-peer-id',
        time: '09:41')));
    await tester.pump();
    expect(find.byType(ChatWidget), findsNothing,
        reason: 'the chat tab has never been opened');
    expect(chat.messages, hasLength(1));

    harness.stateController.endOfCall();
    await tester.pump(const Duration(milliseconds: 300));
    harness.startCallWith(grace);
    await tester.pump(const Duration(milliseconds: 300));

    await tester.tap(find.bySemanticsLabel('Chat'));
    await tester.pumpAndSettle();

    expect(find.text('written to Ada alone'), findsNothing);
    expect(chat.messages, isEmpty);
  });
}
