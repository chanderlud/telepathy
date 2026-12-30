import 'package:flutter/semantics.dart';
import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/screens/home/home_page.dart';
import 'package:telepathy/widgets/chat/chat_widget.dart';

import '../../../support/fake_contact.dart';
import '../../home/support/layout_harness.dart';

const String _toAda = 'Ada, here is the reviewed budget.';
const String _forGrace = 'Grace, can we go through the plan?';

final FakeContact _ada =
    FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
final FakeContact _grace =
    FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');

/// Holds each send until the test releases it, like a slow network.
class _GatedTelepathy extends FakeTelepathy {
  /// One gate per send, in the order the backend received them.
  final List<Completer<void>> gates = <Completer<void>>[];

  /// Why the backend refuses the sends it is released for.
  DartError? refusal;

  @override
  Future<void> sendChat({required ChatMessage message}) async {
    final Completer<void> gate = Completer<void>();
    gates.add(gate);
    await gate.future;
    if (refusal case final DartError error) throw error;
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

/// Held send [index] reaches the backend.
Future<void> _deliver(WidgetTester tester, _Rig rig, [int index = 0]) async {
  rig.backend.gates[index].complete();
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 300));
}

void main() {
  testWidgets('a second Send while the first is in flight is ignored',
      (WidgetTester tester) async {
    final _Rig rig = await _boot(tester);
    await _openChat(tester, rig);
    await _send(tester, _toAda);
    const String rest = ' Sending the slides next.';
    await tester.enterText(_composer(), _toAda + rest);

    await tester.tap(find.bySemanticsLabel('Send message'));
    await tester.pump();

    expect(rig.backend.gates, hasLength(1),
        reason: 'the draft is not handed to the backend twice');
    await _deliver(tester, rig);
    expect(
        rig.backend.sentChats.map((ChatMessage m) => m.text), <String>[_toAda]);
    expect(_draft(tester), rest);

    // The rest of the draft goes out with the next Send.
    await tester.tap(find.bySemanticsLabel('Send message'));
    await tester.pump();
    expect(rig.backend.gates, hasLength(2));
    await _deliver(tester, rig, 1);
    expect(rig.backend.sentChats.map((ChatMessage m) => m.text),
        <String>[_toAda, rest]);
    expect(_draft(tester), isEmpty);
  });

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

  testWidgets('a send the backend refuses says why and keeps the draft',
      (WidgetTester tester) async {
    final _Rig rig = await _boot(tester);
    await _openChat(tester, rig);
    rig.backend.refusal = const DartError(message: 'Ada is unreachable');
    await _send(tester, _toAda);

    await _deliver(tester, rig);

    expect(find.text('Message Send Failed'), findsOneWidget);
    expect(find.text('Ada is unreachable'), findsOneWidget);
    expect(rig.chat.messages, isEmpty);
    expect(_draft(tester), _toAda, reason: 'the message can be sent again');
  });

  testWidgets('a refusal that arrives after the call changed is not shown',
      (WidgetTester tester) async {
    final _Rig rig = await _boot(tester);
    await _openChat(tester, rig);
    rig.backend.refusal = const DartError(message: 'Ada is unreachable');
    await _send(tester, _toAda);

    rig.harness.stateController.endOfCall();
    await tester.pump(const Duration(seconds: 1));
    rig.harness.startCallWith(_grace);
    await tester.pump(const Duration(milliseconds: 300));
    await _deliver(tester, rig);

    expect(find.text('Message Send Failed'), findsNothing,
        reason: 'the failure belongs to a call that is over');
    expect(tester.takeException(), isNull);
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

  testWidgets('the Send button is unavailable while a message is in flight',
      (WidgetTester tester) async {
    final _Rig rig = await _boot(tester);
    await _openChat(tester, rig);
    await _send(tester, _toAda);

    final SemanticsNode send =
        tester.getSemantics(find.bySemanticsLabel('Send message'));
    expect(send.getSemanticsData().hasAction(SemanticsAction.tap), isFalse);

    await _deliver(tester, rig);
    expect(
        tester
            .getSemantics(find.bySemanticsLabel('Send message'))
            .getSemanticsData()
            .hasAction(SemanticsAction.tap),
        isTrue);
  });

  testWidgets(
      "a send held across a call change does not release the next call's "
      'send', (WidgetTester tester) async {
    final _Rig rig = await _boot(tester);
    await _openChat(tester, rig);
    await _send(tester, _toAda);

    // Grace's call replaces Ada's while the message to Ada is in flight,
    // and a reply to Grace is sent.
    rig.harness.stateController.endOfCall();
    await tester.pump(const Duration(seconds: 1));
    rig.harness.startCallWith(_grace);
    await tester.pump(const Duration(milliseconds: 300));
    const String reply = 'Are you back on the line?';
    await _send(tester, reply);
    expect(rig.backend.gates, hasLength(2));

    // The message to Ada completes while the reply to Grace is in flight.
    await _deliver(tester, rig);

    expect(rig.chat.sending, isTrue,
        reason: "Grace's send is still in flight after Ada's ended");
    expect(
        tester
            .getSemantics(find.bySemanticsLabel('Send message'))
            .getSemanticsData()
            .hasAction(SemanticsAction.tap),
        isFalse,
        reason: "Ada's send ending must not reopen Send while Grace's is in "
            'flight');

    await tester.tap(find.bySemanticsLabel('Send message'));
    await tester.pump();
    expect(rig.backend.gates, hasLength(2),
        reason: 'the reply is not handed to the backend twice');

    await _deliver(tester, rig, 1);
    expect(rig.backend.sentChats.map((ChatMessage m) => m.text),
        <String>[_toAda, reply]);
    expect(rig.chat.messages.single.text, reply);
    expect(_draft(tester), isEmpty);
  });

  test('a claim that ended a send cannot end the next send', () {
    final StateController calls = StateController();
    final ChatStateController chat =
        ChatStateController(FakeSoundPlayer(), calls);
    addTearDown(() {
      chat.dispose();
      calls.dispose();
    });
    calls.setPendingContact(_ada);
    calls.setActiveContact(_ada);

    final first = chat.beginSend();
    expect(first, isNotNull, reason: 'the first send starts');
    chat.endSend(first!);
    expect(chat.sending, isFalse, reason: 'the first send ended');

    final second = chat.beginSend();
    expect(second, isNotNull, reason: 'the next send starts');
    chat.endSend(first);
    expect(chat.sending, isTrue, reason: "the first send's claim is spent");
    chat.endSend(second!);
    expect(chat.sending, isFalse);
  });

  testWidgets(
      'a file attached while a message is in flight stays in the composer',
      (WidgetTester tester) async {
    final _Rig rig = await _boot(tester);
    await _openChat(tester, rig);
    final Uint8List pdf = Uint8List.fromList('%PDF-1.7\n'.codeUnits);
    await rig.chat.addAttachment('first.pdf', () => Stream.value(pdf),
        generation: rig.chat.callGeneration);
    await _send(tester, _toAda);
    await rig.chat.addAttachment('second.pdf', () => Stream.value(pdf),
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
    await rig.chat.addAttachment('budget.pdf', () => Stream.value(pdf),
        generation: rig.chat.callGeneration);
    await _send(tester, _toAda);

    await _deliver(tester, rig);

    expect(rig.chat.messages.single.text, _toAda);
    expect(_draft(tester), isEmpty);
    expect(rig.chat.attachments, isEmpty);
  });
}
