import 'dart:convert';

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/chat/chat_widget.dart';

import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';
import 'support/fake_chat_message.dart';

/// A 1 x 1 PNG; the preview is sized explicitly, so its pixels don't matter.
final Uint8List _png = base64Decode(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==');

const String _photo = 'harbour-sunset-2026-12-04.png';
const String _notes = 'design-review-notes-ü.pdf';

/// Pumps the wide home page in a direct call with Ada, whose chat holds a
/// photo and a document.
Future<ChatStateController> _pumpChat(WidgetTester tester) async {
  final harness = await Harness.create();
  final ada = FakeContact(id: 'ada-lovelace', contactNickname: 'Ada Lovelace');
  harness.addContact(ada);
  setCanvasSize(tester, const Size(1280, 800));
  await pumpApp(tester, harness);

  final chat =
      tester.element(find.byType(ChatWidget)).read<ChatStateController>();
  chat.files[_photo] = (null, Image.memory(_png, width: 320, height: 180));
  chat.files[_notes] = (null, null);
  chat.messages.addAll([
    FakeChatMessage(
      text: 'Here is the view from the pier, and the notes.',
      senderPeerId: ada.peerId(),
      time: '18:42',
      attachments: [(_photo, Uint8List(0)), (_notes, Uint8List(0))],
    ),
  ]);
  // Starting the call activates the chat, which rebuilds the message list.
  harness.startCallWith(ada);
  await tester.pumpAndSettle();
  return chat;
}

void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets(
      'tapping an image attachment opens a preview that Esc or a tap closes',
      (WidgetTester tester) async {
    await _pumpChat(tester);
    final preview = find.bySemanticsLabel('Attachment preview');
    expect(preview, findsNothing);

    await tester.tap(find.bySemanticsLabel('Preview $_photo'));
    await tester.pumpAndSettle();
    expect(preview, findsOneWidget);
    expect(find.byType(TpDialog), findsNothing,
        reason: 'the preview shows the bare image over the scrim');

    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(preview, findsNothing);

    await tester.tap(find.bySemanticsLabel('Preview $_photo'));
    await tester.pumpAndSettle();
    expect(preview, findsOneWidget);
    await tester.tap(preview);
    await tester.pumpAndSettle();
    expect(preview, findsNothing);
  });

  testWidgets('right-clicking an attachment opens its menu without errors',
      (WidgetTester tester) async {
    await _pumpChat(tester);

    await tester.tap(find.text('Attachment: $_notes'),
        buttons: kSecondaryMouseButton);
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull,
        reason: 'the menu rows must find their Material ancestor');
    expect(find.text('Copy'), findsOneWidget);

    // A click anywhere else closes the menu.
    await tester.tapAt(const Offset(640, 20));
    await tester.pumpAndSettle();
    expect(find.text('Copy'), findsNothing);

    await tester.tap(find.bySemanticsLabel('Preview $_photo'),
        buttons: kSecondaryMouseButton);
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
    expect(find.text('Copy'), findsOneWidget);
    expect(find.bySemanticsLabel('Attachment preview'), findsNothing,
        reason: 'a right-click opens the menu, not the preview');
  });

  testWidgets('chat input buttons are named for their actions',
      (WidgetTester tester) async {
    await _pumpChat(tester);

    expect(
        tester.getSemantics(find.ancestor(
            of: find.bySemanticsLabel('Attachment button icon'),
            matching: find.byType(TpIconButton))),
        isSemantics(
            label: 'Attach file',
            isButton: true,
            isEnabled: true,
            hasEnabledState: true));
    expect(
        tester.getSemantics(find.ancestor(
            of: find.bySemanticsLabel('Send button icon'),
            matching: find.byType(TpIconButton))),
        isSemantics(
            label: 'Send message',
            isButton: true,
            isEnabled: true,
            hasEnabledState: true));
  });
}
