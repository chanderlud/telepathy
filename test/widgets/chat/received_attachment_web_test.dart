// @dart=3.4

@TestOn('chrome')
library;

import 'dart:async';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/widgets/chat/attachment_menu.dart';
import 'package:web/web.dart' as web;

import '../../support/fake_contact.dart';
import '../../support/test_page.dart';
import '../home/support/layout_harness.dart' show FakeSoundPlayer;
import 'support/received_chat.dart';

@JS('HTMLAnchorElement.prototype')
external JSObject get _anchorPrototype;

/// What the web build says about a file it handed to the browser.
void main() {
  late ChatStateController chat;

  setUp(() {
    // The browser must not write the downloads.
    final JSAny? click = _anchorPrototype['click'];
    _anchorPrototype['click'] = (() {}).toJS;
    addTearDown(() => _anchorPrototype['click'] = click);

    final StateController calls = StateController();
    chat = ChatStateController(FakeSoundPlayer(), calls);
    addTearDown(calls.dispose);
    addTearDown(chat.dispose);
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    calls.setAcceptedCall(ada, 1);
    calls.handleConnectedEvent();
  });

  /// Receives a file and accepts it, which hands it to the browser.
  Future<ChatAttachment> receive(WidgetTester tester, String name) async {
    chat.messageReceived(receivedChat(
      text: 'The notes',
      time: '09:41',
      attachments: [
        (name, Uint8List.fromList(const [1, 2, 3]))
      ],
    ));
    final ChatAttachment attachment = chat.messages.last.attachments.single;
    await chat.saveFile(attachment);
    return attachment;
  }

  Future<void> openMenu(WidgetTester tester, ChatAttachment attachment) async {
    await pumpPageInShell(tester, const SizedBox.expand());
    unawaited(showChatAttachmentMenu(
      tester.element(find.byType(TestPage)),
      globalPosition: const Offset(240, 180),
      file: attachment.file!,
    ));
    await tester.pumpAndSettle();
  }

  final Finder downloaded = find.textContaining('downloaded');

  testWidgets('a download the browser took is called downloaded',
      (WidgetTester tester) async {
    final ChatAttachment attachment = await receive(tester, 'notes.txt');

    expect(attachment.state, AttachmentState.ready);
    await openMenu(tester, attachment);
    expect(downloaded, findsOneWidget);
  });

  testWidgets('a download the browser refused waits for another try',
      (WidgetTester tester) async {
    final JSObject urls = web.window['URL'];
    final JSAny? createObjectURL = urls['createObjectURL'];
    JSAny refuse(JSAny blob) => throw StateError('out of memory');
    urls['createObjectURL'] = refuse.toJS;
    addTearDown(() => urls['createObjectURL'] = createObjectURL);

    final ChatAttachment attachment = await receive(tester, 'notes.txt');

    expect(attachment.state, AttachmentState.waiting);
    expect(attachment.file, isNull);
  });
}
