import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/chat/attachments/file_row.dart';

import '../../support/control_finders.dart';
import '../../support/platform/downloads_directory.dart';
import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';
import 'support/received_chat.dart';

/// Text and file names a peer chooses, at sizes and in scripts that break
/// layouts which only ever saw a short Latin sentence.
void main() {
  setUpAll(Harness.loadAppFont);

  late TemporaryDownloads downloads;

  setUp(() => downloads = TemporaryDownloads.install());

  final Map<String, String> texts = <String, String>{
    'one unbroken word of 20 000 letters': 'W' * 20000,
    'five thousand emoji': '👩🏽‍🚀' * 5000,
    'five hundred short lines': List<String>.filled(500, 'ok').join('\n'),
    'text that turns its direction around':
        'invoice\u202Efdp.exe \u2067مرحبا بالعالم\u2069 שלום \u202Dend',
    'letters stacked with combining marks':
        List<String>.filled(40, 'Z\u0351\u0351\u036B\u0343\u0312\u0489').join(),
    'only spaces and tabs': ' \t \u3000 ',
  };

  for (final Size canvas in const <Size>[Size(400, 800), Size(1280, 800)]) {
    testWidgets(
        'messages no layout was written for fit the chat at '
        '${canvas.width.toInt()} px', (WidgetTester tester) async {
      final Harness harness = await Harness.create();
      final FakeContact ada =
          FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
      harness.addContact(ada);
      setCanvasSize(tester, canvas);
      await pumpApp(tester, harness);
      harness.startCallWith(ada);
      await tester.pump(const Duration(milliseconds: 300));
      if (canvas.width < 600) {
        await tester.tap(find.bySemanticsLabel('Chat'));
        await tester.pumpAndSettle();
      }
      final ChatStateController chat = Provider.of<ChatStateController>(
          tester.element(find.text('Message')),
          listen: false);

      for (final MapEntry(key: what, value: text) in texts.entries) {
        chat.messageReceived(
            receivedChat(text: text, callId: harness.stateController.callId!));
        await tester.pump();
        expect(tester.takeException(), isNull, reason: what);
      }
      expect(chat.messages, hasLength(texts.length));

      // The composer keeps its place under whatever the peer sent.
      final Rect field = tester.getRect(find.text('Message'));
      expect(field.bottom, lessThanOrEqualTo(canvas.height));
      expect(
          tester.getRect(buttonOf(find.bySemanticsLabel('Send message'))).right,
          lessThanOrEqualTo(canvas.width));

      // Every message can be scrolled to.
      // The list only knows its real length once it has laid the messages out,
      // so the drag ends past the end and settles back.
      await tester.drag(find.byType(ListView).last, const Offset(0, -100000));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(find.byType(TpSelectableText), findsWidgets);
    });

    testWidgets(
        'file names no layout was written for fit the chat at '
        '${canvas.width.toInt()} px', (WidgetTester tester) async {
      final Harness harness = await Harness.create();
      final FakeContact ada =
          FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
      harness.addContact(ada);
      setCanvasSize(tester, canvas);
      await pumpApp(tester, harness);
      harness.startCallWith(ada);
      await tester.pump(const Duration(milliseconds: 300));
      if (canvas.width < 600) {
        await tester.tap(find.bySemanticsLabel('Chat'));
        await tester.pumpAndSettle();
      }
      final ChatStateController chat = Provider.of<ChatStateController>(
          tester.element(find.text('Message')),
          listen: false);
      final List<String> names = <String>[
        '${'ü' * 300}.pdf',
        '${'報告書' * 60}.txt',
        'invoice\u202Efdp.exe',
        '../../../../etc/passwd',
        'CON.txt',
        '👩🏽‍🚀' * 40,
        '.',
      ];

      chat.messageReceived(receivedChat(
        text: '',
        callId: harness.stateController.callId!,
        attachments: <(String, Uint8List)>[
          for (final String name in names) (name, Uint8List(3)),
        ],
      ));
      await tester.pump();
      expect(tester.takeException(), isNull);
      // Rows of saved files show the names they were saved under.
      await tester
          .runAsync(() => Future.wait(chat.waitingFiles.map(chat.saveFile)));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(downloads.savedNames, hasLength(names.length));
      for (final String saved in downloads.savedNames) {
        expect(saved, isNot(contains('/')));
        expect(saved, isNot(contains('\u202E')));
        expect(
            find.byWidgetPredicate(
                (Widget row) => row is FileRow && row.name == saved),
            findsOneWidget);
      }

      // Files in the draft keep the names the user gave them.
      for (final String name in names.take(3)) {
        await tester.runAsync(() => chat.addAttachment(
            name, () => Stream<List<int>>.value(<int>[1, 2, 3]),
            generation: chat.callGeneration));
        await tester.pump();
        expect(tester.takeException(), isNull, reason: name);
      }
      expect(chat.attachments, hasLength(3));
      expect(
          tester.getRect(buttonOf(find.bySemanticsLabel('Send message'))).right,
          lessThanOrEqualTo(canvas.width));
    });
  }
}
