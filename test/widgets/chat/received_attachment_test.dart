import 'dart:io' show FileSystemException;
import 'dart:math' show min;
import 'dart:typed_data';

import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/chat/chat_widget.dart';

import '../../support/downloads_directory.dart';
import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';
import 'support/fake_chat_message.dart';

final FakeContact _ada =
    FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');

/// Reads [paragraph] the way a user does: its characters ordered left to right
/// by where they were laid out.
String _visualOrder(RenderParagraph paragraph) {
  final String text = paragraph.text.toPlainText();
  final List<(double, String)> placed = <(double, String)>[];
  for (int i = 0; i < text.length; i++) {
    final List<TextBox> boxes = paragraph.getBoxesForSelection(
        TextSelection(baseOffset: i, extentOffset: i + 1));
    if (boxes.isEmpty) continue;
    placed.add((boxes.map((TextBox box) => box.left).reduce(min), text[i]));
  }
  placed.sort(((double, String) a, (double, String) b) => a.$1.compareTo(b.$1));
  return placed.map(((double, String) entry) => entry.$2).join();
}

void main() {
  setUpAll(Harness.loadAppFont);

  late TemporaryDownloads downloads;
  setUp(() => downloads = TemporaryDownloads.install());

  /// Opens the chat of a call with Ada, who sends an attachment named
  /// [peerName], and waits until its row is on screen.
  Future<void> receive(WidgetTester tester, String peerName) async {
    final Harness harness = await Harness.create();
    harness.addContact(_ada);
    setCanvasSize(tester, const Size(1280, 800));
    await pumpApp(tester, harness);
    harness.startCallWith(_ada);
    await tester.pumpAndSettle();

    final ChatStateController chat =
        tester.element(find.byType(ChatWidget)).read<ChatStateController>();
    final FakeChatMessage message = FakeChatMessage(
      text: '',
      senderPeerId: _ada.peerId(),
      time: '10:00',
      attachments: [(peerName, Uint8List.fromList('PEER'.codeUnits))],
    );
    // The save uses the real file system, which needs real time.
    await tester.runAsync(() async {
      chat.messageReceived(message);
      while (message.attachments().single.$2.isNotEmpty) {
        await Future<void>.delayed(const Duration(milliseconds: 1));
      }
    });
    await tester.pumpAndSettle();
  }

  testWidgets('the row of a received file ends in its real extension',
      (WidgetTester tester) async {
    await receive(tester, 'invoice\u202Efdp.exe');

    final RenderParagraph row = tester
        .renderObject<RenderParagraph>(find.textContaining('Attachment: '));
    expect(_visualOrder(row), endsWith('.exe'));
    expect(downloads.savedNames, ['invoicefdp.exe']);
    expect(row.text.toPlainText(), 'Attachment: invoicefdp.exe');
    expect(find.text('Not saved'), findsNothing);
  });

  testWidgets('a file that could not be saved says so, and cannot be copied',
      (WidgetTester tester) async {
    downloads.available = Future<void>.error(
        const FileSystemException('The Downloads folder is gone'))
      ..ignore();
    await receive(tester, 'minutes.pdf');

    expect(find.text('Attachment: minutes.pdf'), findsOneWidget);
    expect(find.text('Not saved'), findsOneWidget);

    await tester.tap(find.text('Attachment: minutes.pdf'),
        buttons: kSecondaryMouseButton);
    await tester.pumpAndSettle();
    expect(
        tester
            .widget<TpMenuItem>(find.ancestor(
                of: find.text('Copy'), matching: find.byType(TpMenuItem)))
            .onPressed,
        isNull);
  });
}
