import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/screens/home/home_page.dart';
import 'package:telepathy/widgets/chat/chat_widget.dart';

import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';

const String _toAda = 'Ada, here is the reviewed budget.';
const String _forGrace = 'Grace, can we go through the plan?';

final FakeContact _ada =
    FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
final FakeContact _grace =
    FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');

/// Holds the first send until the test releases it, like a slow network.
class _GatedTelepathy extends FakeTelepathy {
  final Completer<void> gate = Completer<void>();

  @override
  Future<void> sendChat({required ChatMessage message}) async {
    await gate.future;
    await super.sendChat(message: message);
  }
}

/// What the tests drive.
typedef _Rig = ({
  Harness harness,
  ChatStateController chat,
  _GatedTelepathy backend,
});

/// The chat composer's text field.
Finder _composer() => find.descendant(
    of: find.byType(ChatWidget), matching: find.byType(EditableText));

String _draft(WidgetTester tester) =>
    tester.widget<EditableText>(_composer()).controller.text;

/// Narrow layout with both contacts, before any call.
Future<_Rig> _boot(WidgetTester tester) async {
  final _GatedTelepathy backend = _GatedTelepathy();
  final Harness harness = await Harness.create(telepathy: backend);
  harness
    ..addContact(_ada)
    ..addContact(_grace);
  setCanvasSize(tester, const Size(400, 800));
  await pumpApp(tester, harness);
  return (
    harness: harness,
    chat: tester.element(find.byType(HomePage)).read<ChatStateController>(),
    backend: backend,
  );
}

/// The chat tab open during Ada's call.
Future<void> _openChat(WidgetTester tester, _Rig rig) async {
  rig.harness.startCallWith(_ada);
  await tester.pump(const Duration(milliseconds: 300));
  await tester.tap(find.bySemanticsLabel('Chat'));
  await tester.pumpAndSettle();
}

Future<void> _send(WidgetTester tester, String text) async {
  await tester.enterText(_composer(), text);
  await tester.tap(find.bySemanticsLabel('Send message'));
  await tester.pump();
}

/// The held send reaches the backend.
Future<void> _deliver(WidgetTester tester, _Rig rig) async {
  rig.backend.gate.complete();
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 300));
}

/// A message's delivery completes after an await. What it may touch
/// belongs to the call and the draft that sent it.
void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets(
      "a send that completes after the call changed leaves the next call's "
      'conversation and draft alone', (WidgetTester tester) async {
    final _Rig rig = await _boot(tester);
    await _openChat(tester, rig);
    await _send(tester, _toAda);

    // Grace's call replaces Ada's while the message to Ada is in flight,
    // and a reply to Grace is drafted.
    rig.harness.stateController.endOfCall();
    await tester.pump(const Duration(seconds: 1));
    rig.harness.startCallWith(_grace);
    await tester.pump(const Duration(milliseconds: 300));
    await tester.enterText(_composer(), _forGrace);
    await _deliver(tester, rig);

    expect(
        rig.backend.sentChats.map((ChatMessage m) => m.text), <String>[_toAda],
        reason: 'the message to Ada was sent');
    expect(rig.chat.messages, isEmpty,
        reason: "Ada's message does not join Grace's conversation");
    expect(find.text(_toAda), findsNothing);
    expect(_draft(tester), _forGrace, reason: "Grace's draft survives");
  });

  testWidgets('text typed while a message is in flight stays in the composer',
      (WidgetTester tester) async {
    final _Rig rig = await _boot(tester);
    await _openChat(tester, rig);
    await _send(tester, _toAda);
    await tester.enterText(_composer(), '$_toAda Sending the slides next.');

    await _deliver(tester, rig);

    expect(rig.chat.messages.single.text, _toAda);
    expect(_draft(tester), ' Sending the slides next.');
  });

  testWidgets(
      'a file attached while a message is in flight stays in the composer',
      (WidgetTester tester) async {
    final _Rig rig = await _boot(tester);
    await _openChat(tester, rig);
    final Uint8List pdf = Uint8List.fromList('%PDF-1.7\n'.codeUnits);
    rig.chat.addAttachmentMemory('first.pdf', pdf,
        generation: rig.chat.callGeneration);
    await _send(tester, _toAda);
    rig.chat.addAttachmentMemory('second.pdf', pdf,
        generation: rig.chat.callGeneration);

    await _deliver(tester, rig);

    expect(rig.chat.attachments, hasLength(1));
    expect(rig.chat.attachments.single.$1, startsWith('second'),
        reason: 'only the file attached after the send started remains');
    expect(_draft(tester), isEmpty);
  });

  testWidgets('a delivered message empties the draft it was sent from',
      (WidgetTester tester) async {
    final _Rig rig = await _boot(tester);
    await _openChat(tester, rig);
    final Uint8List pdf = Uint8List.fromList('%PDF-1.7\n'.codeUnits);
    rig.chat.addAttachmentMemory('budget.pdf', pdf,
        generation: rig.chat.callGeneration);
    await _send(tester, _toAda);

    await _deliver(tester, rig);

    expect(rig.chat.messages.single.text, _toAda);
    expect(_draft(tester), isEmpty);
    expect(rig.chat.attachments, isEmpty);
  });
}
