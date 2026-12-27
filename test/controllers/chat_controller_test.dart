import 'dart:async';
import 'dart:convert';
import 'dart:io' as io;
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/io_shim.dart';
import 'package:telepathy/models/index.dart';

import '../support/downloads_directory.dart';
import '../support/fake_contact.dart';
import '../widgets/chat/support/received_chat.dart';
import '../widgets/chat/support/fake_chat_message.dart';
import '../widgets/home/support/layout_harness.dart' show FakeSoundPlayer;

final FakeContact _ada =
    FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
final FakeContact _grace =
    FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');

/// A 1 x 1 PNG.
final Uint8List _png = base64Decode(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==');

/// A message the local user sent, as the backend builds it for sending.
FakeChatMessage _sent(String text) => FakeChatMessage(
      text: text,
      time: '09:41',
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
  late int callsStarted;

  void startCall(FakeContact contact) {
    calls.setAcceptedCall(contact, ++callsStarted);
    calls.handleConnectedEvent();
  }

  /// A message [from] sent in the current call, or in [callId].
  ReceivedChat message(
    String text, {
    FakeContact? from,
    int? callId,
    List<(String, Uint8List)> attachments = const <(String, Uint8List)>[],
  }) =>
      receivedChat(
        text: text,
        callId: callId ?? calls.callId!,
        peerId: (from ?? _ada).peerId(),
        attachments: attachments,
      );

  /// Hands [messages] to the chat together, and returns once the backend would
  /// count every delivery as answered.
  Future<void> receive(List<ReceivedChat> messages) =>
      Future.wait(messages.map(chat.messageReceived));

  setUp(() {
    downloads = TemporaryDownloads.install();
    callsStarted = 0;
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
      _sent('Here is the budget'),
      sentText: 'Here is the budget',
      sentAttachments: [('budget.pdf', _bytes('mine'), file: sent)],
    );

    await receive([
      message('And mine', attachments: [('budget.pdf', _bytes('theirs'))]),
    ]);

    expect(_attachment(chat, 0).file?.path, sent.path);
    expect(await _savedContent(chat, 1), 'theirs');
  });

  test('files with one name attached in the same millisecond stay apart',
      () async {
    for (int i = 0; i < 30; i++) {
      expect(
        await chat.addAttachment(
          'scan.png',
          () => Stream<List<int>>.value(<int>[i]),
          generation: chat.callGeneration,
        ),
        isTrue,
      );
    }
    final List<String> names = <String>[
      for (final DraftAttachment attachment in chat.attachments) attachment.$1,
    ];
    expect(names.toSet(), hasLength(30),
        reason: 'every draft has its own name');
    expect(
        names.every(
            (String name) => name.startsWith('scan-') && name.endsWith('.png')),
        isTrue,
        reason: 'the name and its extension survive');

    chat.removeAttachment(names[7]);
    expect(chat.attachments, hasLength(29));
    expect(chat.attachments.map((DraftAttachment a) => a.$2.single),
        isNot(contains(7)),
        reason: 'only the chosen file left the draft');

    chat.messageSent(
      _sent(''),
      sentText: '',
      sentAttachments: <DraftAttachment>[chat.attachments.first],
    );
    expect(chat.attachments, hasLength(28),
        reason: 'a send takes only the files it carried');
  });

  test('two messages with one attachment name get a file each', () async {
    await receive([
      message('Monday', attachments: [('notes.txt', _bytes('monday'))]),
      message('Tuesday', attachments: [('notes.txt', _bytes('tuesday'))]),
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
      message('From Ada', attachments: [('notes.txt', _bytes('ada'))]),
    ]);

    calls.endOfCall();
    startCall(_grace);
    downloads.available = Future<void>.value();
    await receive([
      message('From Grace',
          from: _grace, attachments: [('notes.txt', _bytes('grace'))]),
    ]);
    available.complete();
    await late;

    expect(downloads.savedNames, ['notes (1).txt', 'notes.txt'],
        reason: "Ada's file is saved all the same");
    expect(chat.messages.single.text, 'From Grace');
    expect(await _savedContent(chat, 0), 'grace');
  });

  test(
      'a message from a call that ended is saved but not shown in the next one',
      () async {
    final int adasCall = calls.callId!;
    calls.endOfCall();
    startCall(_grace);

    await receive([
      message('one last thing',
          callId: adasCall, attachments: [('notes.txt', _bytes('ada'))]),
      message('Hello', from: _grace),
    ]);

    expect(chat.messages.single.text, 'Hello');
    expect(downloads.savedNames, ['notes.txt']);
  });

  test('a contact past the file limit saves nothing more, also in a new call',
      () async {
    await receive([
      for (int i = 0; i < 4; i++)
        message('batch $i', attachments: [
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
          message('one more',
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
      message('disk image', attachments: [
        for (int i = 0;
            i < ChatStateController.maxAutoSavedBytes ~/ chunk.length;
            i++)
          ('part-$i.bin', chunk),
      ]),
      message('checksum', attachments: [('sum.txt', _bytes('1'))]),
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

    downloads.available = Future<void>.value();
    await receive([
      message('checksum again', attachments: [('sum.txt', _bytes('1'))]),
    ]);
    expect(_attachment(chat, 2).notSaved, isFalse,
        reason: 'the failed files no longer count');
  });

  test('a failed save returns its share to the contact it was for', () async {
    final Completer<void> available = Completer<void>();
    downloads.available = available.future;
    final Future<void> failed = receive([
      message('scans', attachments: [
        for (int i = 0; i < ChatStateController.maxAutoSavedFiles; i++)
          ('scan-$i.txt', _bytes('scan')),
      ]),
    ]);
    // The saves fail during a call with someone else, who has used nothing.
    calls.endOfCall();
    startCall(_grace);
    available.completeError(const io.FileSystemException('unplugged'));
    await failed;
    downloads.available = Future<void>.value();

    calls.endOfCall();
    startCall(_ada);
    await receive([
      message('the scans again', attachments: [
        for (int i = 0; i <= ChatStateController.maxAutoSavedFiles; i++)
          ('scan-$i.txt', _bytes('scan')),
      ]),
    ]);

    expect(
        chat.messages.single.attachments
            .map((ChatAttachment attachment) => attachment.notSaved),
        [
          for (int i = 0; i < ChatStateController.maxAutoSavedFiles; i++) false,
          true,
        ]);
  });

  test(
      'the oldest message goes with its attachment, and later rows keep theirs',
      () async {
    await receive([
      message('first', attachments: [('first.txt', _bytes('one'))]),
      message('second', attachments: [('second.txt', _bytes('two'))]),
    ]);
    for (int i = 2; i < 500; i++) {
      unawaited(chat.messageReceived(message('message $i')));
    }
    expect(chat.messages, hasLength(500));

    await receive([
      message('last', attachments: [('last.txt', _bytes('three'))]),
    ]);

    expect(chat.messages, hasLength(500));
    expect(chat.messages.first.text, 'second');
    expect(await _savedContent(chat, 0), 'two');
    expect(await _savedContent(chat, 499), 'three');
  });

  test('an image past the preview limit drops only the oldest preview',
      () async {
    await receive([
      for (int i = 0; i <= 50; i++)
        message('photo $i', attachments: [('photo-$i.png', _png)]),
    ]);

    expect(_attachment(chat, 0).preview, isNull);
    expect(await io.File(_attachment(chat, 0).file!.path).readAsBytes(), _png);
    expect(_attachment(chat, 1).preview, isNotNull);
    expect(_attachment(chat, 50).preview, isNotNull);
  });

  test('previews past the memory limit drop the oldest ones', () async {
    // An image keeps the bytes it was decoded from, here 8 MiB each.
    final Uint8List photo = Uint8List(8 * 1024 * 1024)..setAll(0, _png);
    await receive([
      for (int i = 0; i < 10; i++)
        message('photo $i', attachments: [('photo-$i.png', photo)]),
    ]);

    expect([for (int i = 0; i < 10; i++) _attachment(chat, i).preview != null],
        [false, false, for (int i = 2; i < 10; i++) true]);
  });

  group('the image cache lets go of the bytes of a preview', () {
    /// Receives [count] different photos and decodes them, as showing them does.
    /// Returns what the image cache keeps each one under.
    Future<List<Object>> showPhotos(WidgetTester tester, int count) async {
      final List<Object> keys = <Object>[];
      await tester.runAsync(() async {
        for (int i = 0; i < count; i++) {
          await receive([
            message('photo $i',
                attachments: [('photo-$i.png', Uint8List.fromList(_png))]),
          ]);
          final ImageProvider image =
              chat.messages.last.attachments.single.preview!.image;
          final Completer<void> decoded = Completer<void>();
          final ImageStream stream = image.resolve(ImageConfiguration.empty);
          final ImageStreamListener listener =
              ImageStreamListener((ImageInfo info, bool _) {
            info.dispose();
            decoded.complete();
          });
          stream.addListener(listener);
          await decoded.future;
          stream.removeListener(listener);
          keys.add(await image.obtainKey(ImageConfiguration.empty));
        }
      });
      return keys;
    }

    List<bool> cached(List<Object> keys) =>
        [for (final Object key in keys) imageCache.containsKey(key)];

    testWidgets('when newer previews push it out', (WidgetTester tester) async {
      final List<Object> keys = await showPhotos(tester, 51);

      expect(cached(keys), [false, for (int i = 1; i <= 50; i++) true]);
    });

    testWidgets('when its message leaves the chat',
        (WidgetTester tester) async {
      final List<Object> keys = await showPhotos(tester, 1);
      expect(cached(keys), [true]);

      for (int i = 0; i < 500; i++) {
        unawaited(chat.messageReceived(message('message $i')));
      }
      await tester.pump();

      expect(cached(keys), [false]);
    });

    testWidgets('when the call is over', (WidgetTester tester) async {
      final List<Object> keys = await showPhotos(tester, 2);
      expect(cached(keys), [true, true]);

      calls.endOfCall();
      startCall(_grace);
      // Calls are held back for a second after one ends.
      await tester.pump(const Duration(seconds: 1));

      expect(cached(keys), [false, false]);
    });
  });
}
