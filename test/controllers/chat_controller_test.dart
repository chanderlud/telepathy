import 'dart:async';
import 'dart:convert';
import 'dart:io' as io;
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/utils/io_shim.dart';
import 'package:telepathy/models/index.dart';

import '../support/downloads_directory.dart';
import '../support/fake_contact.dart';
import '../widgets/chat/support/fake_chat_message.dart';
import '../widgets/home/support/layout_harness.dart' show FakeSoundPlayer;

final FakeContact _ada =
    FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
final FakeContact _grace =
    FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');

/// A 1 x 1 PNG.
final Uint8List _png = base64Decode(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==');

FakeChatMessage _message(
  String text, {
  FakeContact? from,
  List<(String, Uint8List)> attachments = const <(String, Uint8List)>[],
}) =>
    FakeChatMessage(
      text: text,
      senderPeerId: (from ?? _ada).peerId(),
      time: '09:41',
      attachments: attachments,
    );

Uint8List _bytes(String content) => utf8.encode(content);

/// The attachment row of the message at [index].
ChatAttachment _attachment(ChatStateController chat, int index) =>
    chat.messages[index].attachments.single;

/// What the file behind the row of the message at [index] holds.
Future<String> _savedContent(ChatStateController chat, int index) =>
    io.File(_attachment(chat, index).file!.path).readAsString();

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late TemporaryDownloads downloads;
  late StateController calls;
  late ChatStateController chat;

  void startCall(FakeContact contact) {
    calls.setPendingContact(contact);
    calls.setActiveContact(contact);
  }

  /// Hands [messages] to the chat together, the way the backend does, and
  /// returns once every one of them has been handled. The chat drops the bytes
  /// of a message when it is done with it.
  Future<void> receive(List<FakeChatMessage> messages) async {
    final Completer<void> handled = Completer<void>();
    void listener() {
      final bool done = messages.every((FakeChatMessage message) => message
          .attachments()
          .every(((String, Uint8List) attachment) => attachment.$2.isEmpty));
      if (done && !handled.isCompleted) handled.complete();
    }

    chat.addListener(listener);
    messages.forEach(chat.messageReceived);
    await handled.future;
    chat.removeListener(listener);
  }

  setUp(() {
    downloads = TemporaryDownloads.install();
    calls = StateController();
    chat = ChatStateController(FakeSoundPlayer(), calls);
    addTearDown(calls.dispose);
    addTearDown(chat.dispose);
    startCall(_ada);
  });

  test('a peer attachment leaves the row of a sent file with its name alone',
      () async {
    final File sent = File('/home/ada/Documents/budget.pdf');
    chat.messageSent(
      _message('Here is the budget',
          from: _grace, attachments: [('budget.pdf', Uint8List(0))]),
      sentText: 'Here is the budget',
      sentAttachments: [('budget.pdf', _bytes('mine'), file: sent)],
    );

    await receive([
      _message('And mine', attachments: [('budget.pdf', _bytes('theirs'))]),
    ]);

    expect(_attachment(chat, 0).file?.path, sent.path);
    expect(await _savedContent(chat, 1), 'theirs');
  });

  test('two messages with one attachment name get a file each', () async {
    await receive([
      _message('Monday', attachments: [('notes.txt', _bytes('monday'))]),
      _message('Tuesday', attachments: [('notes.txt', _bytes('tuesday'))]),
    ]);

    expect(downloads.savedNames, ['notes (1).txt', 'notes.txt']);
    expect(await _savedContent(chat, 0), 'monday');
    expect(await _savedContent(chat, 1), 'tuesday');
    expect({
      _attachment(chat, 0).name,
      _attachment(chat, 1).name
    }, {
      'notes.txt',
      'notes (1).txt'
    }, reason: 'each row shows the name its file was saved under');
  });

  test('a save that finishes after its call stays out of the next call',
      () async {
    final Completer<void> available = Completer<void>();
    downloads.available = available.future;
    final Future<void> late = receive([
      _message('From Ada', attachments: [('notes.txt', _bytes('ada'))]),
    ]);

    calls.endOfCall();
    startCall(_grace);
    downloads.available = Future<void>.value();
    await receive([
      _message('From Grace',
          from: _grace, attachments: [('notes.txt', _bytes('grace'))]),
    ]);
    available.complete();
    await late;

    expect(downloads.savedNames, ['notes (1).txt', 'notes.txt'],
        reason: "Ada's file is saved all the same");
    expect(chat.messages.single.message.text, 'From Grace');
    expect(await _savedContent(chat, 0), 'grace');
  });

  test('a contact past the file limit saves nothing more, also in a new call',
      () async {
    await receive([
      for (int i = 0; i < 4; i++)
        _message('batch $i', attachments: [
          for (int j = 0; j < ChatStateController.maxAutoSavedFiles ~/ 4; j++)
            ('scan-$i-$j.txt', _bytes('scan')),
        ]),
    ]);
    expect(
        downloads.savedNames, hasLength(ChatStateController.maxAutoSavedFiles));
    expect(
        chat.messages
            .expand((ChatEntry entry) => entry.attachments)
            .any((ChatAttachment attachment) => attachment.notSaved),
        isFalse);

    Future<void> receiveOneMore(FakeContact from) => receive([
          _message('one more',
              from: from, attachments: [('extra.txt', _bytes('extra'))]),
        ]);

    await receiveOneMore(_ada);
    expect(chat.messages.last.attachments.single.notSaved, isTrue);

    calls.endOfCall();
    startCall(_ada);
    await receiveOneMore(_ada);
    expect(_attachment(chat, 0).notSaved, isTrue);
    expect(downloads.savedNames, isNot(contains('extra.txt')));

    calls.endOfCall();
    startCall(_grace);
    await receiveOneMore(_grace);
    expect(_attachment(chat, 0).notSaved, isFalse);
    expect(await _savedContent(chat, 0), 'extra');
  });

  test('files still being saved count towards the size limit', () async {
    // The saves are held and then fail, so nothing this large is written.
    final Completer<void> available = Completer<void>();
    downloads.available = available.future;
    final Uint8List chunk = Uint8List(8 * 1024 * 1024);
    final Future<void> handled = receive([
      _message('disk image', attachments: [
        for (int i = 0;
            i < ChatStateController.maxAutoSavedBytes ~/ chunk.length;
            i++)
          ('part-$i.bin', chunk),
      ]),
      _message('checksum', attachments: [('sum.txt', _bytes('1'))]),
    ]);

    expect(
        chat.messages.first.attachments
            .any((ChatAttachment attachment) => attachment.notSaved),
        isFalse);
    expect(_attachment(chat, 1).notSaved, isTrue);

    available.completeError(const io.FileSystemException('unplugged'));
    await handled;
    expect(
        chat.messages.first.attachments
            .every((ChatAttachment attachment) => attachment.notSaved),
        isTrue,
        reason: 'a file that could not be written is not saved either');
  });

  test(
      'the oldest message goes with its attachment, and later rows keep theirs',
      () async {
    await receive([
      _message('first', attachments: [('first.txt', _bytes('one'))]),
      _message('second', attachments: [('second.txt', _bytes('two'))]),
    ]);
    for (int i = 2; i < 500; i++) {
      chat.messageReceived(_message('message $i'));
    }
    expect(chat.messages, hasLength(500));

    await receive([
      _message('last', attachments: [('last.txt', _bytes('three'))]),
    ]);

    expect(chat.messages, hasLength(500));
    expect(chat.messages.first.message.text, 'second');
    expect(await _savedContent(chat, 0), 'two');
    expect(await _savedContent(chat, 499), 'three');
  });

  test('an image past the preview limit drops only the oldest preview',
      () async {
    await receive([
      for (int i = 0; i <= 50; i++)
        _message('photo $i', attachments: [('photo-$i.png', _png)]),
    ]);

    expect(_attachment(chat, 0).preview, isNull);
    expect(await io.File(_attachment(chat, 0).file!.path).readAsBytes(), _png);
    expect(_attachment(chat, 1).preview, isNotNull);
    expect(_attachment(chat, 50).preview, isNotNull);
  });
}
