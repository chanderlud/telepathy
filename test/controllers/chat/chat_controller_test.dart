import 'dart:async';
import 'dart:convert';
import 'dart:io' as io;
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/files/file_name.dart';
import 'package:telepathy/core/platform/io_shim.dart';
import 'package:telepathy/models/index.dart';

import '../../support/platform/downloads_directory.dart';
import '../../support/fake_contact.dart';
import '../../widgets/chat/support/received_chat.dart';
import '../../widgets/chat/support/fake_chat_message.dart';
import '../../widgets/home/support/layout_harness.dart' show FakeSoundPlayer;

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

  void receive(List<ReceivedChat> messages) =>
      messages.forEach(chat.messageReceived);

  /// Accepts the file of the message at [index].
  Future<bool> save(int index) => chat.saveFile(_attachment(chat, index));

  setUp(() {
    downloads = TemporaryDownloads.install();
    callsStarted = 0;
    calls = StateController();
    chat = ChatStateController(FakeSoundPlayer(), calls);
    addTearDown(calls.dispose);
    addTearDown(chat.dispose);
    startCall(_ada);
  });

  test('a received file is written only once the user saves it', () async {
    receive([
      message('The notes', attachments: [('notes.txt', _bytes('monday'))]),
    ]);
    await pumpEventQueue();

    expect(_attachment(chat, 0).state, AttachmentState.waiting);
    expect(downloads.savedNames, isEmpty);

    expect(await save(0), isTrue);
    expect(_attachment(chat, 0).state, AttachmentState.ready);
    expect(await _savedContent(chat, 0), 'monday');
    expect(chat.waitingFiles, isEmpty);
  });

  test('a discarded file is never written', () async {
    receive([
      message('Holiday', attachments: [('pier.png', _png)]),
    ]);
    chat.discardFile(_attachment(chat, 0));
    await save(0);

    expect(_attachment(chat, 0).state, AttachmentState.discarded);
    expect(_attachment(chat, 0).preview, isNull);
    expect(chat.waitingFiles, isEmpty);
    expect(downloads.savedNames, isEmpty);
  });

  test('a file deleted elsewhere is shown as deleted in the chat', () async {
    receive([
      message('The notes', attachments: [('notes.txt', _bytes('monday'))]),
    ]);
    await save(0);
    chat.fileDeletedAt(_attachment(chat, 0).file!.path);

    expect(_attachment(chat, 0).state, AttachmentState.deleted);
    expect(_attachment(chat, 0).file, isNull);
  });

  test('a file attached in place of one being sent stays in the composer',
      () async {
    Future<void> attach(String content) =>
        chat.addAttachment('notes.txt', () => Stream.value(_bytes(content)),
            generation: chat.callGeneration);
    await attach('old');
    await attach('other');
    expect([for (final draft in chat.attachments) draft.$1],
        ['notes.txt', 'notes (1).txt']);

    final List<DraftAttachment> sent = List.of(chat.attachments);
    chat.removeAttachment('notes.txt');
    await attach('new');
    chat.messageSent(_sent(''), sentText: '', sentAttachments: sent);

    expect(chat.attachments.single.$1, 'notes.txt');
    expect(chat.attachments.single.$2, _bytes('new'));
  });

  test('saving twice at once writes one file', () async {
    receive([
      message('The notes', attachments: [('notes.txt', _bytes('monday'))]),
    ]);

    await Future.wait([save(0), save(0)]);

    expect(downloads.savedNames, ['notes.txt']);
  });

  test('a file that could not be saved waits for another try', () async {
    receive([
      message('The notes', attachments: [('notes.txt', _bytes('monday'))]),
    ]);
    downloads.available =
        Future<void>.error(const io.FileSystemException('unplugged'))..ignore();

    expect(await save(0), isFalse);
    expect(_attachment(chat, 0).state, AttachmentState.waiting);
    expect(chat.waitingFiles, hasLength(1));

    downloads.available = Future<void>.value();
    expect(await save(0), isTrue);
    expect(await _savedContent(chat, 0), 'monday');
  });

  test('a peer attachment leaves the row of a sent file with its name alone',
      () async {
    final File sent = File('/home/ada/Documents/budget.pdf');
    chat.messageSent(
      _sent('Here is the budget'),
      sentText: 'Here is the budget',
      sentAttachments: [('budget.pdf', _bytes('mine'), file: sent)],
    );

    receive([
      message('And mine', attachments: [('budget.pdf', _bytes('theirs'))]),
    ]);
    await save(1);

    expect(_attachment(chat, 0).file?.path, sent.path);
    expect(await _savedContent(chat, 1), 'theirs');
  });

  test('many files with one name stay apart', () async {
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
    expect(names.first, 'scan.png');
    expect(names.last, 'scan (29).png');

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

  test('one send at a time, and none outside a call', () {
    int notifications = 0;
    chat.addListener(() => notifications++);

    final SendClaim? first = chat.beginSend();
    expect(first, isNotNull);
    expect(chat.sending, isTrue);
    expect(notifications, 1);
    expect(chat.beginSend(), isNull, reason: 'the first send is in flight');
    expect(notifications, 1);

    chat.endSend(first!);
    expect(chat.sending, isFalse);
    expect(notifications, 2);
    chat.endSend(first);
    expect(notifications, 2, reason: 'a claim ends once');

    calls.endOfCall();
    expect(chat.active, isFalse);
    expect(chat.beginSend(), isNull, reason: 'no call to send in');
    expect(chat.sending, isFalse);
  });

  test('news about the same call keeps its send, draft and generation',
      () async {
    await chat.addAttachment('scan.png', () => Stream<List<int>>.value(_png),
        generation: chat.callGeneration);
    final SendClaim claim = chat.beginSend()!;
    final int generation = chat.callGeneration;
    int notifications = 0;
    chat.addListener(() => notifications++);

    // The state of the call changes, but not the call.
    calls.mute();
    calls.setStatus('Active');

    expect(chat.callGeneration, generation);
    expect(chat.sending, isTrue);
    expect(chat.attachments, hasLength(1));
    expect(notifications, 0);

    calls.endOfCall();
    expect(chat.callGeneration, generation + 1);
    expect(chat.sending, isFalse, reason: 'the send ended with its call');
    expect(chat.attachments, isEmpty);
    expect(notifications, 1);
    chat.endSend(claim);
    expect(notifications, 1, reason: 'the old claim is no longer held');

    startCall(_ada);
    expect(chat.callGeneration, generation + 2,
        reason: 'the same contact calling again is another call');
  });

  test('a file read for a call that ended is dropped without a complaint',
      () async {
    final int generation = chat.callGeneration;
    final StreamController<List<int>> read = StreamController<List<int>>();
    final Future<bool> pending = chat
        .addAttachment('scan.png', () => read.stream, generation: generation);
    read.add(_png);
    await pumpEventQueue();
    calls.endOfCall();
    read.add(_png);
    await read.close();

    expect(await pending, isTrue, reason: 'nothing is too large, so no error');
    expect(chat.attachments, isEmpty);

    startCall(_grace);
    expect(
        await chat.addAttachment(
            'scan.png', () => Stream<List<int>>.value(_png),
            generation: generation),
        isTrue);
    expect(chat.attachments, isEmpty,
        reason: 'a file for the earlier call stays out of this one');
  });

  test('a file that does not fit beside the others is refused', () async {
    Stream<List<int>> megabytes(int count) => Stream<List<int>>.fromIterable(
        List<List<int>>.filled(count, Uint8List(1024 * 1024)));
    Future<bool> attach(String name, Stream<List<int>> Function() read,
            {int? size}) =>
        chat.addAttachment(name, read,
            generation: chat.callGeneration, size: size);

    expect(await attach('holiday.mov', () => megabytes(7)), isTrue);
    expect(chat.attachments, hasLength(1));

    bool opened = false;
    expect(
        await attach('too-large.iso', () {
          opened = true;
          return megabytes(1);
        }, size: 1024 * 1024),
        isFalse);
    expect(opened, isFalse, reason: 'the reported size already rules it out');

    expect(await attach('wrong-size.iso', () => megabytes(1), size: 1), isFalse,
        reason: 'what arrives is counted, whatever size was reported');
    expect(await attach('unknown-size.iso', () => megabytes(1)), isFalse);
    expect(chat.attachments, hasLength(1));

    const int room = ChatStateController.maxDraftBytes - 7 * 1024 * 1024;
    expect(
        await attach(
            'fits-exactly.bin', () => Stream<List<int>>.value(Uint8List(room)),
            size: room),
        isTrue);
    expect(await attach('one-byte.bin', () => Stream<List<int>>.value([0])),
        isFalse);
    expect(await attach('empty.txt', () => const Stream<List<int>>.empty()),
        isTrue,
        reason: 'an empty file takes no room');
    expect(chat.attachments, hasLength(3));
  });

  test(
      'two files read at once that only fit one at a time: the second is '
      'refused', () async {
    const int half = 5 * 1024 * 1024;
    final StreamController<List<int>> first = StreamController<List<int>>();
    final StreamController<List<int>> second = StreamController<List<int>>();
    final Future<bool> a = chat.addAttachment('a.mov', () => first.stream,
        generation: chat.callGeneration);
    final Future<bool> b = chat.addAttachment('b.mov', () => second.stream,
        generation: chat.callGeneration);

    // Each read sees an empty draft while its bytes arrive.
    first.add(Uint8List(half));
    second.add(Uint8List(half));
    await pumpEventQueue();
    await first.close();
    await second.close();

    expect(await a, isTrue);
    expect(await b, isFalse);
    expect(chat.attachments.single.$1, 'a.mov');
  });

  test('a file whose call ended after its last byte is dropped quietly',
      () async {
    final StreamController<List<int>> read = StreamController<List<int>>();
    final Future<bool> pending = chat.addAttachment(
        'scan.png', () => read.stream,
        generation: chat.callGeneration);
    read.add(_png);
    await pumpEventQueue();
    calls.endOfCall();
    await read.close();

    expect(await pending, isTrue);
    expect(chat.attachments, isEmpty);
  });

  test('the rest of a file is not read once its call has ended', () async {
    bool cancelled = false;
    final StreamController<List<int>> disk =
        StreamController<List<int>>(onCancel: () => cancelled = true);
    final Future<bool> adding = chat.addAttachment(
        'scan.pdf', () => disk.stream,
        generation: chat.callGeneration);
    disk.add(_bytes('first page'));
    await pumpEventQueue();
    expect(cancelled, isFalse);

    calls.endOfCall();
    disk.add(_bytes('second page'));

    expect(await adding, isTrue);
    expect(cancelled, isTrue);
    expect(chat.attachments, isEmpty);
  });

  test('files that are no images do not count as previews', () async {
    receive([
      message('photos', attachments: [
        for (int i = 0; i < 50; i++) ('photo-$i.png', _png),
      ]),
      message('papers', attachments: [
        for (int i = 0; i < 10; i++) ('paper-$i.pdf', _bytes('page')),
      ]),
      message('one more', attachments: [('last.txt', _bytes('text'))]),
    ]);
    chat.messageSent(_sent('mine'), sentText: 'mine', sentAttachments: [
      ('mine.png', _png, file: null),
    ]);

    expect(
        chat.messages.first.attachments
            .where((ChatAttachment photo) => photo.preview != null),
        hasLength(49),
        reason: '50 previews are kept, and one of them is the new image');
  });

  test(
      'a call with another contact that follows without a pause starts a '
      'new chat', () async {
    receive([message('For Ada only')]);
    chat.messageInput.text = 'a draft for Ada';
    final int generation = chat.callGeneration;
    int notifications = 0;
    chat.addListener(() => notifications++);

    // The call moves to Grace with no idle state in between.
    calls.setActiveContact(_grace);

    expect(chat.active, isTrue);
    expect(chat.callGeneration, generation + 1);
    expect(chat.messages, isEmpty);
    expect(chat.messageInput.text, isEmpty);
    expect(notifications, 1);
  });

  test('messages and files that are not pictures leave the previews alone',
      () async {
    receive([
      message('A picture', attachments: [('photo.png', _png)]),
    ]);
    expect(chat.messages.single.sent, isFalse);
    expect(_attachment(chat, 0).preview, isNotNull);
    int notifications = 0;
    chat.addListener(() => notifications++);

    // More files than the chat keeps previews for, none of them a picture.
    receive([
      message('Notes', attachments: [
        for (int i = 0; i < 60; i++) ('notes-$i.txt', _bytes('notes')),
      ]),
    ]);
    chat.messageSent(_sent('Thanks'),
        sentText: 'Thanks', sentAttachments: <DraftAttachment>[]);

    expect(_attachment(chat, 0).preview, isNotNull);
    expect(notifications, 2, reason: 'a received and a sent message');
    chat.attachments.add(('a.txt', _bytes('a'), file: null));
    chat.removeAttachment('a.txt');
    expect(notifications, 3);
  });

  test('a sent message takes its own text and files out of the composer', () {
    final Map<String, DraftAttachment> drafts = <String, DraftAttachment>{};
    DraftAttachment draft(String name) =>
        drafts.putIfAbsent(name, () => (name, _bytes(name), file: null));
    void compose(String text, List<String> files) {
      chat.messageInput.text = text;
      chat.attachments
        ..clear()
        ..addAll(files.map(draft));
    }

    compose('On my way', <String>['a.txt', 'b.txt', 'c.txt']);
    chat.messageSent(_sent('On my way'),
        sentText: 'On my way',
        sentAttachments: <DraftAttachment>[draft('a.txt'), draft('c.txt')]);
    expect(chat.messageInput.text, isEmpty);
    expect(
        chat.attachments.map((DraftAttachment a) => a.$1), <String>['b.txt']);
    expect(chat.messages.last.sent, isTrue);
    expect(chat.messages.last.attachments.map((ChatAttachment a) => a.name),
        <String>['a.txt', 'c.txt']);
    expect(chat.messages.last.attachments.first.state, AttachmentState.ready);

    // Typed on while the message was in flight.
    compose('On my way — five minutes', <String>[]);
    chat.messageSent(_sent('On my way'),
        sentText: 'On my way', sentAttachments: <DraftAttachment>[]);
    expect(chat.messageInput.text, ' — five minutes');
    expect(chat.messageInput.selection.baseOffset, ' — five minutes'.length);

    // Rewritten while the message was in flight.
    compose('Running late', <String>[]);
    chat.messageSent(_sent('On my way'),
        sentText: 'On my way', sentAttachments: <DraftAttachment>[]);
    expect(chat.messageInput.text, 'Running late');

    // Only files were sent, and text was typed since.
    compose('Here they are', <String>['a.txt']);
    chat.messageSent(_sent(''),
        sentText: '', sentAttachments: <DraftAttachment>[draft('a.txt')]);
    expect(chat.messageInput.text, 'Here they are');
    expect(chat.attachments, isEmpty);
  });

  test('the composer and the conversation can be cleared', () async {
    receive([message('Hello')]);
    chat.messageInput.text = 'draft';
    chat.attachments.add(('a.txt', _bytes('a'), file: null));
    int notifications = 0;
    chat.addListener(() => notifications++);

    chat.clearInput();
    expect(chat.messageInput.text, isEmpty);
    expect(chat.attachments, isEmpty);
    expect(chat.messages, hasLength(1), reason: 'the conversation stays');
    expect(notifications, 1);

    chat.messageInput.text = 'draft';
    chat.clearState();
    expect(chat.messages, isEmpty);
    expect(chat.messageInput.text, isEmpty);
    expect(notifications, 2);
  });

  test('a file is an image by its extension, in either case', () {
    for (final String name in <String>[
      'photo.png',
      'PHOTO.PNG',
      'scan.Jpeg',
      'anim.gif',
      'old.bmp',
      'web.webp',
      'fax.tiff',
      'holiday.2026.jpg',
    ]) {
      expect(isImageName(name), isTrue, reason: name);
    }
    for (final String name in <String>[
      'notes.txt',
      'photo.png.zip',
      'archive.tar',
      'README',
    ]) {
      expect(isImageName(name), isFalse, reason: name);
    }
  });

  test('two messages with one attachment name get a file each', () async {
    receive([
      message('Monday', attachments: [('notes.txt', _bytes('monday'))]),
      message('Tuesday', attachments: [('notes.txt', _bytes('tuesday'))]),
    ]);
    await Future.wait([save(0), save(1)]);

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
    receive([
      message('From Ada', attachments: [('notes.txt', _bytes('ada'))]),
    ]);
    final Future<bool> late = save(0);

    calls.endOfCall();
    startCall(_grace);
    downloads.available = Future<void>.value();
    receive([
      message('From Grace',
          from: _grace, attachments: [('notes.txt', _bytes('grace'))]),
    ]);
    await save(0);
    available.complete();
    await late;

    expect(downloads.savedNames, ['notes (1).txt', 'notes.txt'],
        reason: "Ada's file is saved all the same");
    expect(chat.messages.single.text, 'From Grace');
    expect(await _savedContent(chat, 0), 'grace');
  });

  test('files still waiting can be saved after their call', () async {
    receive([
      message('The notes', attachments: [('notes.txt', _bytes('ada'))]),
    ]);
    final int adasCall = calls.callId!;
    calls.endOfCall();
    startCall(_grace);
    // The core can deliver a message after the call it belongs to.
    receive([
      message('one last thing',
          callId: adasCall, attachments: [('agenda.txt', _bytes('late'))]),
      message('Hello', from: _grace),
    ]);

    expect(chat.messages.single.text, 'Hello');
    expect(chat.waitingFiles.map((ChatAttachment file) => file.name),
        ['notes.txt', 'agenda.txt']);
    expect(
        chat.waitingFiles.map((ChatAttachment file) => file.senderId).toSet(),
        {_ada.peerId()});

    await Future.wait(chat.waitingFiles.map(chat.saveFile));
    expect(downloads.savedNames, ['agenda.txt', 'notes.txt']);
  });

  test('a contact past the file limit is refused, also in a new call',
      () async {
    receive([
      for (int i = 0; i < 4; i++)
        message('batch $i', attachments: [
          for (int j = 0; j < ChatStateController.maxWaitingFiles ~/ 4; j++)
            ('scan-$i-$j.txt', _bytes('scan')),
        ]),
    ]);
    expect(chat.waitingFiles, hasLength(ChatStateController.maxWaitingFiles));

    AttachmentState receiveOneMore(FakeContact from) {
      receive([
        message('one more',
            from: from, attachments: [('extra.txt', _bytes('extra'))]),
      ]);
      return chat.messages.last.attachments.single.state;
    }

    expect(receiveOneMore(_ada), AttachmentState.refused);
    calls.endOfCall();
    startCall(_ada);
    expect(receiveOneMore(_ada), AttachmentState.refused);

    calls.endOfCall();
    startCall(_grace);
    expect(receiveOneMore(_grace), AttachmentState.waiting);

    calls.endOfCall();
    startCall(_ada);
    chat.discardFile(chat.waitingFiles.first);
    expect(receiveOneMore(_ada), AttachmentState.waiting,
        reason: 'the discarded file made room');
  });

  test('a file past the size limit is refused and not kept', () {
    final Uint8List chunk = Uint8List(8 * 1024 * 1024);
    receive([
      message('disk image', attachments: [
        for (int i = 0;
            i < ChatStateController.maxWaitingBytes ~/ chunk.length;
            i++)
          ('part-$i.bin', chunk),
      ]),
      message('checksum', attachments: [('sum.txt', _bytes('1'))]),
    ]);

    expect(
        chat.messages.first.attachments
            .map((ChatAttachment attachment) => attachment.state)
            .toSet(),
        {AttachmentState.waiting});
    expect(_attachment(chat, 1).state, AttachmentState.refused);
    expect(_attachment(chat, 1).data, isNull);
  });

  test(
      'the oldest message goes with its attachment, and later rows keep theirs',
      () async {
    receive([
      message('first', attachments: [('first.txt', _bytes('one'))]),
      message('second', attachments: [('second.txt', _bytes('two'))]),
    ]);
    for (int i = 2; i < 500; i++) {
      chat.messageReceived(message('message $i'));
    }
    expect(chat.messages, hasLength(500));

    receive([
      message('last', attachments: [('last.txt', _bytes('three'))]),
    ]);

    expect(chat.messages, hasLength(500));
    expect(chat.messages.first.text, 'second');
    await Future.wait([save(0), save(499)]);
    expect(await _savedContent(chat, 0), 'two');
    expect(await _savedContent(chat, 499), 'three');
  });

  test('an image past the preview limit drops only the oldest preview',
      () async {
    receive([
      for (int i = 0; i <= 50; i++)
        message('photo $i', attachments: [('photo-$i.png', _png)]),
    ]);

    expect(_attachment(chat, 0).preview, isNull);
    expect(_attachment(chat, 0).data, _png);
    expect(_attachment(chat, 1).preview, isNotNull);
    expect(_attachment(chat, 50).preview, isNotNull);
  });

  test('previews past the memory limit drop the oldest ones', () async {
    // An image keeps the bytes it was decoded from, here 8 MiB each.
    final Uint8List photo = Uint8List(8 * 1024 * 1024)..setAll(0, _png);
    receive([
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
          receive([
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
        chat.messageReceived(message('message $i'));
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
