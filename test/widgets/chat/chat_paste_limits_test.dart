import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:super_clipboard/super_clipboard.dart';
import 'package:telepathy/app.dart' show navigatorKey;
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/controllers/chat_input_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';

import '../../support/fake_clipboard.dart';
import '../../support/fake_contact.dart';
import '../../ui/support.dart';
import '../home/support/layout_harness.dart';

const int _mebibyte = 1024 * 1024;

/// Another application fills the clipboard, so neither the number of images
/// nor their size is Telepathy's to choose. A paste must leave no more in the
/// composer than one message can carry.
void main() {
  late ChatStateController chat;
  late ChatInputController input;

  /// Pastes [items] in a call with Ada, with the app on screen.
  Future<void> paste(
      WidgetTester tester, List<ClipboardDataReader> items) async {
    final StateController calls = StateController();
    chat = ChatStateController(FakeSoundPlayer(), calls);
    final FocusNode focus = FocusNode();
    input = ChatInputController(chatStateController: chat, focusNode: focus);
    addTearDown(calls.dispose);
    addTearDown(chat.dispose);
    addTearDown(focus.dispose);
    await tester.pumpWidget(
        tpTestApp(navigatorKey: navigatorKey, home: const SizedBox()));
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    calls.setPendingContact(ada);
    calls.setActiveContact(ada);

    await input.handlePaste(ClipboardReader(items),
        generation: chat.callGeneration);
    await tester.pumpAndSettle();
  }

  testWidgets('an image within the limit is attached whole',
      (WidgetTester tester) async {
    final Uint8List image = Uint8List.fromList(
        <int>[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);
    await paste(tester, [
      FakeClipboardItem.png(
          'chart.png',
          FakeClipboardFile([image.sublist(0, 3), image.sublist(3)],
              fileSize: image.length)),
    ]);

    expect(chat.attachments.single.$1, startsWith('chart'));
    expect(chat.attachments.single.$2, image);
    expect(find.text('Too much for one message'), findsNothing);
  });

  testWidgets('an image that reports too large a size is not read',
      (WidgetTester tester) async {
    final FakeClipboardFile poster = FakeClipboardFile([Uint8List(8)],
        fileSize: ChatStateController.maxDraftBytes + 1);
    await paste(tester, [FakeClipboardItem.png('poster.png', poster)]);

    expect(poster.bytesRead, 0);
    expect(chat.attachments, isEmpty);
    expect(find.text('Too much for one message'), findsOneWidget);
  });

  testWidgets('an image of unknown size is read only up to the limit',
      (WidgetTester tester) async {
    final FakeClipboardFile endless =
        FakeClipboardFile(List.filled(20, Uint8List(_mebibyte)));
    await paste(tester, [FakeClipboardItem.png('poster.png', endless)]);

    expect(chat.attachments, isEmpty);
    expect(endless.bytesRead, 8 * _mebibyte,
        reason: 'the eighth chunk is the first that does not fit');
    expect(find.text('Too much for one message'), findsOneWidget);
  });

  testWidgets('one image offered in two formats is attached once',
      (WidgetTester tester) async {
    await paste(tester, [
      FakeClipboardItem('chart', {
        Formats.png: FakeClipboardFile.of(Uint8List(16)),
        Formats.tiff: FakeClipboardFile.of(Uint8List(64)),
      }),
    ]);

    expect(chat.attachments.single.$2, hasLength(16),
        reason: 'the format the application lists first is taken');
  });

  testWidgets('one paste attaches no more files than a message can carry',
      (WidgetTester tester) async {
    await paste(tester, [
      for (int i = 0; i <= ChatStateController.maxDraftFiles + 1; i++)
        FakeClipboardItem.png(
            'icon-$i.png', FakeClipboardFile.of(Uint8List(1024))),
    ]);

    expect(chat.attachments, hasLength(ChatStateController.maxDraftFiles));
    expect(find.text('Too much for one message'), findsOneWidget,
        reason: 'a paste reports what it left out once');
  });

  testWidgets('the images of one paste share the size limit',
      (WidgetTester tester) async {
    await paste(tester, [
      for (int i = 0; i < 10; i++)
        FakeClipboardItem.png(
            'photo-$i.png', FakeClipboardFile.of(Uint8List(_mebibyte))),
    ]);

    expect(chat.attachments, hasLength(7));
    expect(find.text('Too much for one message'), findsOneWidget);
  });
}
