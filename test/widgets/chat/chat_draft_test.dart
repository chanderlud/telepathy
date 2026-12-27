import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/screens/home/home_page.dart';
import 'package:telepathy/widgets/chat/chat_widget.dart';

import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';
import 'support/received_chat.dart';

const String _draft = 'note intended only for Ada';
const String _fromAda = 'Could you send me the notes from Tuesday’s review?';

/// The start of a PDF, as the file picker or a paste hands it over.
final Uint8List _pdf = Uint8List.fromList('%PDF-1.7\n%âãÏÓ\n'.codeUnits);

/// The chat composer's text field.
Finder _composer() => find.descendant(
    of: find.byType(ChatWidget), matching: find.byType(EditableText));

Future<void> _openTab(WidgetTester tester, String label) async {
  await tester.tap(find.bySemanticsLabel(label));
  await tester.pumpAndSettle();
}

/// Narrow layout, in a call with Ada, with the chat tab open on a message
/// from her and a reply drafted with a file attached; then the composer
/// loses focus and the Call tab is opened, which unbuilds the chat tab.
Future<ChatStateController> _leaveDraftForAda(
    WidgetTester tester, Harness harness, FakeContact ada) async {
  setCanvasSize(tester, const Size(400, 800));
  await pumpApp(tester, harness);
  final ChatStateController chat =
      tester.element(find.byType(HomePage)).read<ChatStateController>();

  harness.startCallWith(ada);
  await tester.pump(const Duration(milliseconds: 300));
  await _openTab(tester, 'Chat');

  unawaited(chat.messageReceived(
      receivedChat(text: _fromAda, peerId: ada.peerId(), time: '10:14')));
  await tester.enterText(_composer(), _draft);
  await chat.addAttachment('q3-budget-draft-ü.pdf', () => Stream.value(_pdf),
      generation: chat.callGeneration);
  await tester.pump();
  expect(find.text(_fromAda), findsOneWidget);
  expect(find.text(_draft), findsOneWidget);
  expect(find.textContaining('q3-budget-draft-ü'), findsOneWidget,
      reason: 'the attachment waits in the composer');

  FocusManager.instance.primaryFocus?.unfocus();
  await tester.pump();
  await _openTab(tester, 'Call');
  expect(find.byType(ChatWidget), findsNothing,
      reason: 'the narrow layout builds only the open tab');
  return chat;
}

void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets(
      'a draft left in the closed chat tab ends with its call and is never '
      'sent to the next contact', (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    final FakeContact grace =
        FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');
    harness
      ..addContact(ada)
      ..addContact(grace);
    final ChatStateController chat =
        await _leaveDraftForAda(tester, harness, ada);

    // Ada hangs up (the backend's CallEnded path) while the chat tab is
    // closed. The pump also outlasts the one-second redial cooldown.
    harness.stateController.endOfCall();
    await tester.pump(const Duration(seconds: 1));
    expect(chat.messageInput.text, isEmpty,
        reason: 'the draft belonged to the call with Ada');
    expect(chat.attachments, isEmpty);
    expect(chat.messages, isEmpty);

    harness.startCallWith(grace);
    await tester.pump(const Duration(milliseconds: 300));
    await _openTab(tester, 'Chat');

    expect(find.text('Chat disabled'), findsNothing,
        reason: 'the call with Grace enables the chat');
    await tester.tap(find.bySemanticsLabel('Send message'));
    await tester.pumpAndSettle();
    expect(harness.telepathy.sentChats, isEmpty,
        reason: 'nothing written for Ada may reach Grace');

    expect(tester.widget<EditableText>(_composer()).controller.text, isEmpty);
    expect(find.text(_draft), findsNothing);
    expect(find.textContaining('q3-budget-draft-ü'), findsNothing);
    expect(find.text(_fromAda), findsNothing,
        reason: 'Ada’s conversation ended with her call');
  });

  testWidgets(
      'a draft survives leaving the chat tab during its call, and Send '
      'delivers it', (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    harness.addContact(ada);
    final ChatStateController chat =
        await _leaveDraftForAda(tester, harness, ada);

    await _openTab(tester, 'Chat');
    expect(find.text(_fromAda), findsOneWidget);
    expect(tester.widget<EditableText>(_composer()).controller.text, _draft);
    expect(find.textContaining('q3-budget-draft-ü'), findsOneWidget);

    await tester.tap(find.bySemanticsLabel('Send message'));
    await tester.pumpAndSettle();
    expect(harness.telepathy.sentChats.map((m) => m.text), <String>[_draft]);
    expect(harness.telepathy.sentChats.single.attachments(), hasLength(1),
        reason: 'the file went with the message');
    expect(chat.attachments, isEmpty, reason: 'sending empties the composer');
    expect(tester.widget<EditableText>(_composer()).controller.text, isEmpty);
  });

  testWidgets(
      'in the wide layout the open chat empties and disables when the call '
      'ends', (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    harness.addContact(ada);
    setCanvasSize(tester, const Size(1280, 800));
    await pumpApp(tester, harness);
    final ChatStateController chat =
        tester.element(find.byType(ChatWidget)).read<ChatStateController>();
    harness.startCallWith(ada);
    await tester.pump(const Duration(milliseconds: 300));
    unawaited(chat.messageReceived(
        receivedChat(text: _fromAda, peerId: ada.peerId(), time: '10:14')));
    await tester.enterText(_composer(), _draft);
    await chat.addAttachment('q3-budget-draft-ü.pdf', () => Stream.value(_pdf),
        generation: chat.callGeneration);
    await tester.pump();
    expect(find.text(_fromAda), findsOneWidget);

    harness.stateController.endOfCall();
    await tester.pump(const Duration(seconds: 1));

    expect(find.text('Chat disabled'), findsOneWidget);
    expect(find.bySemanticsLabel('Send message'), findsNothing);
    expect(tester.widget<EditableText>(_composer()).controller.text, isEmpty);
    expect(find.textContaining('q3-budget-draft-ü'), findsNothing);
    expect(find.text(_fromAda), findsNothing);
  });

  testWidgets(
      'a file that finishes loading after its call ended is not sent to the '
      'next contact', (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    final FakeContact grace =
        FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');
    harness
      ..addContact(ada)
      ..addContact(grace);
    setCanvasSize(tester, const Size(1280, 800));
    await pumpApp(tester, harness);
    final ChatStateController chat =
        tester.element(find.byType(ChatWidget)).read<ChatStateController>();
    harness.startCallWith(ada);
    await tester.pump(const Duration(milliseconds: 300));

    // A file picked for Ada is still being read when she hangs up; the
    // picker hands it over once the call is over.
    harness.stateController.endOfCall();
    await tester.pump(const Duration(seconds: 1));
    await chat.addAttachment('q3-budget-draft-ü.pdf', () => Stream.value(_pdf),
        generation: chat.callGeneration);
    await tester.pump();

    harness.startCallWith(grace);
    await tester.pump(const Duration(milliseconds: 300));
    await tester.tap(find.bySemanticsLabel('Send message'));
    await tester.pumpAndSettle();
    expect(harness.telepathy.sentChats, isEmpty,
        reason: 'the file was picked for Ada');
    expect(find.textContaining('q3-budget-draft-ü'), findsNothing);
  });

  testWidgets('a disposed chat no longer follows calls',
      (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    harness.addContact(ada);
    final ChatStateController chat =
        await _leaveDraftForAda(tester, harness, ada);

    // Unmounting the app disposes the chat controller its provider created;
    // the call state outlives it.
    await tester.pumpWidget(const SizedBox());
    harness.stateController.endOfCall();
    await tester.pump(const Duration(seconds: 1));

    expect(tester.takeException(), isNull,
        reason: 'ending the call must not reach the disposed chat');
    expect(chat.messageInput.text, _draft,
        reason: 'the disposed chat was left alone');
  });
}
