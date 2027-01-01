import 'dart:convert';

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/platform/io_shim.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/chat/chat_widget.dart';

import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';
import 'support/fake_chat_message.dart';
import 'support/received_chat.dart';

/// A 1 x 1 PNG; the preview is sized explicitly, so its pixels don't matter.
final Uint8List _png = base64Decode(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==');

const String _photo = 'harbour-sunset-2026-12-04.png';
const String _notes = 'design-review-notes-ü.pdf';

/// Pumps a direct call with Ada whose chat holds a saved photo and document.
Future<ChatStateController> _pumpChat(WidgetTester tester,
    {Harness? harness}) async {
  harness ??= await Harness.create();
  final ada = FakeContact(id: 'ada-lovelace', contactNickname: 'Ada Lovelace');
  harness.addContact(ada);
  setCanvasSize(tester, const Size(1280, 800));
  await pumpApp(tester, harness);

  final chat =
      tester.element(find.byType(ChatWidget)).read<ChatStateController>();
  chat.messages.add(ChatEntry(
    text: 'Here is the view from the pier, and the notes.',
    time: '18:42',
    sent: false,
    attachments: [
      ChatAttachment(_photo,
          file: File('/home/ada/Downloads/Telepathy/$_photo'))
        ..preview = Image.memory(_png, width: 320, height: 180),
      ChatAttachment(_notes,
          file: File('/home/ada/Downloads/Telepathy/$_notes')),
    ],
  ));
  // Starting the call activates the chat, which rebuilds the message list.
  harness.startCallWith(ada);
  await tester.pumpAndSettle();
  return chat;
}

/// The chat composer's text field.
Finder _messageField() => find.descendant(
    of: find.byType(ChatWidget), matching: find.byType(EditableText));

/// The row of the open menu labelled [label].
Finder _menuRow(String label) =>
    find.ancestor(of: find.text(label), matching: find.byType(TpMenuItem));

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
    expect(tester.getSemantics(preview).flagsCollection.isImage, isTrue);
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

  testWidgets('a message with as many files as it can carry can be sent',
      (WidgetTester tester) async {
    final ChatStateController chat = await _pumpChat(tester);
    for (int i = 1; i <= ChatStateController.maxDraftFiles; i++) {
      await chat.addAttachment(
        'Hafenrundfahrt Hamburg, Speicherstadt $i.jpg',
        () => Stream<List<int>>.value(_png),
        generation: chat.callGeneration,
      );
    }
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);

    expect(tester.getSize(find.byType(ListView).last).height, greaterThan(200),
        reason: 'the conversation keeps some of the panel');
    expect(find.bySemanticsLabel('Send message').hitTestable(), findsOneWidget);

    final Finder last = find.bySemanticsLabel(
        'Remove attachment Hafenrundfahrt Hamburg, Speicherstadt 50.jpg');
    await tester.ensureVisible(last);
    await tester.pumpAndSettle();
    await tester.tap(last);
    await tester.pumpAndSettle();
    expect(chat.attachments, hasLength(49));
  },
      variant: const TargetPlatformVariant(
          <TargetPlatform>{TargetPlatform.android, TargetPlatform.linux}));

  testWidgets(
      'right-clicking an attachment opens its menu, which a click '
      'elsewhere closes', (WidgetTester tester) async {
    await _pumpChat(tester);

    // The menu opens on press, before the button is released.
    final TestGesture gesture = await tester.startGesture(
        tester.getCenter(find.text(_notes)),
        kind: PointerDeviceKind.mouse,
        buttons: kSecondaryMouseButton);
    await tester.pumpAndSettle();
    expect(find.text('Copy'), findsOneWidget);
    await gesture.up();
    await tester.pumpAndSettle();
    expect(find.text('Copy'), findsOneWidget);

    // A click anywhere else closes the menu.
    await tester.tapAt(const Offset(640, 20));
    await tester.pumpAndSettle();
    expect(find.text('Copy'), findsNothing);

    await tester.tap(find.bySemanticsLabel('Preview $_photo'),
        buttons: kSecondaryMouseButton);
    await tester.pumpAndSettle();
    expect(find.text('Copy'), findsOneWidget);
    expect(find.bySemanticsLabel('Attachment preview'), findsNothing,
        reason: 'a right-click opens the menu, not the preview');
  }, variant: TargetPlatformVariant.desktop());

  testWidgets('a pasted picture that was sent has no menu',
      (WidgetTester tester) async {
    final ChatStateController chat = await _pumpChat(tester);
    chat.messageSent(FakeChatMessage(text: 'Look', time: '18:43'),
        sentText: 'Look',
        sentAttachments: <DraftAttachment>[('image.png', _png, file: null)]);
    await tester.pumpAndSettle();

    await tester.tap(find.text('image.png'), buttons: kSecondaryMouseButton);
    await tester.pumpAndSettle();

    expect(find.byType(TpMenuItem), findsNothing);
  }, variant: TargetPlatformVariant.desktop());

  testWidgets(
      'a saved attachment can be copied or shown in its folder, and Copy '
      'hands the file to the clipboard', (WidgetTester tester) async {
    await _pumpChat(tester);

    await tester.tap(find.text(_notes), buttons: kSecondaryMouseButton);
    await tester.pumpAndSettle();
    expect(tester.widget<TpMenuItem>(_menuRow('Copy')).onPressed, isNotNull);
    expect(tester.widget<TpMenuItem>(_menuRow('View in Folder')).onPressed,
        isNotNull,
        reason: 'the tests run on a Linux host, where xdg-open reveals it');

    // flutter test has no native clipboard, so the write itself fails; the
    // failure must be reported rather than escape as an unhandled error.
    final int logsBefore = console.logs.length;
    await tester.tap(find.text('Copy'));
    await tester.pumpAndSettle();
    expect(find.text('Copy'), findsNothing, reason: 'Copy closes the menu');
    await tester.runAsync(() => Future<void>.delayed(Duration.zero));
    expect(
        console.logs
            .skip(logsBefore)
            .map((Log log) => log.message)
            .where((String m) => m.startsWith('Copying attachment')),
        hasLength(1));
  }, variant: TargetPlatformVariant.desktop());

  testWidgets('typing a message and pressing Enter sends it to the contact',
      (WidgetTester tester) async {
    final harness = await Harness.create();
    final ChatStateController chat = await _pumpChat(tester, harness: harness);
    const String text = 'On my way — 5 min 🚲';

    expect(find.text('Message'), findsOneWidget,
        reason: 'the empty composer shows its hint');
    await tester.enterText(_messageField(), text);
    await tester.pump();
    expect(chat.messageInput.text, text);

    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();

    expect(harness.telepathy.sentChats.map((m) => m.text), [text]);
    expect(chat.messageInput.text, isEmpty, reason: 'sending clears input');
    expect(
        find.descendant(of: find.byType(ListView), matching: find.text(text)),
        findsOneWidget);
  });

  testWidgets('Enter on an empty composer sends nothing',
      (WidgetTester tester) async {
    final harness = await Harness.create();
    await _pumpChat(tester, harness: harness);

    await tester.showKeyboard(_messageField());
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(harness.telepathy.sentChats, isEmpty);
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

  testWidgets('a picked file can be removed from the composer by touch',
      (WidgetTester tester) async {
    final ChatStateController chat = await _pumpChat(tester);
    await chat.addAttachment(
        'contract.pdf', () => Stream.value(utf8.encode('signed')),
        generation: chat.callGeneration);
    await tester.pumpAndSettle();

    await tester.tap(find.bySemanticsLabel('Remove attachment contract.pdf'));
    await tester.pumpAndSettle();
    expect(chat.attachments, isEmpty);
    expect(find.text('contract.pdf'), findsNothing);
  });

  testWidgets(
      'the chat follows new messages, but not while the user reads old ones',
      (WidgetTester tester) async {
    final ChatStateController chat = await _pumpChat(tester);
    Future<void> receive(String text) async {
      chat.messageReceived(receivedChat(text: text, peerId: 'ada-lovelace'));
      await tester.pumpAndSettle();
    }

    for (int i = 0; i < 30; i++) {
      await receive('message $i');
    }
    expect(find.text('message 29'), findsOneWidget);

    // A trackpad scrolls by a few pixels at a time.
    final ScrollPosition position = tester
        .state<ScrollableState>(find
            .descendant(
                of: find.byType(ListView).last,
                matching: find.byType(Scrollable))
            .first)
        .position;
    final double newest = position.pixels;
    expect(newest, position.maxScrollExtent);
    final TestPointer trackpad = TestPointer(1, PointerDeviceKind.mouse)
      ..hover(tester.getCenter(find.byType(ListView).last));
    for (int i = 0; i < 10; i++) {
      await tester.sendEventToBinding(trackpad.scroll(const Offset(0, -3)));
      await tester.pump();
    }
    await tester.pumpAndSettle();
    expect(position.pixels, newest - 30);

    await tester.drag(find.byType(ListView).last, const Offset(0, 600));
    await tester.pumpAndSettle();
    final double reading = position.pixels;
    await receive('message 30');
    expect(position.pixels, reading);
    expect(position.extentAfter, greaterThan(500));

    // Back at the newest message, the chat follows again.
    position.jumpTo(position.maxScrollExtent);
    await receive('message 31');
    expect(position.extentAfter, 0);
  });
}
