import 'dart:convert';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/app.dart';
import 'package:telepathy/core/utils/file_utils_native.dart';
import 'package:telepathy/screens/settings/sections/received_files.dart';

import '../../../support/downloads_directory.dart';
import '../../../support/fake_contact.dart';
import '../../../support/mock_app.dart';
import '../../../widgets/chat/support/received_chat.dart';
import '../../../widgets/home/support/layout_harness.dart' show Harness;

const String _adaPeerId = 'peer-ada';

void main() {
  setUpAll(Harness.loadAppFont);

  late TemporaryDownloads downloads;
  setUp(() => downloads = TemporaryDownloads.install());

  /// Pumps until [done] holds, with real time for the file system.
  Future<void> waitFor(WidgetTester tester, bool Function() done) async {
    for (int i = 0; i < 200 && !done(); i++) {
      await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 5)));
      await tester.pump(const Duration(milliseconds: 20));
    }
    expect(done(), isTrue);
  }

  bool shows(String text) => find.text(text).evaluate().isNotEmpty;

  Future<void> pumpSection(WidgetTester tester, MockApp app) => app.pump(tester,
      home: const SingleChildScrollView(child: ReceivedFilesSettings()));

  Future<MockApp> callWithAda() async {
    final MockApp app = await MockApp.create('empty');
    app.profiles
        .addContact('Ada Lovelace', _adaPeerId, telepathy: app.telepathy);
    app.state.setAcceptedCall(
        FakeContact(id: _adaPeerId, contactNickname: 'Ada Lovelace'), 1);
    app.state.handleConnectedEvent();
    return app;
  }

  testWidgets('a call that ends says that its files are waiting',
      (WidgetTester tester) async {
    final MockApp app = await callWithAda();
    await app.preferences.updateAutomaticUpdateChecks(false);
    await tester.pumpWidget(
        MultiProvider(providers: app.providers, child: const TelepathyApp()));
    await settle(tester);
    app.chat.messageReceived(receivedChat(
      text: '',
      attachments: [('minutes.pdf', utf8.encode('minutes'))],
    ));

    app.state.endOfCall();
    await settle(tester);

    expect(
        shows('1 file is waiting in Settings, under Received Files.'), isTrue);
    await tester.pump(const Duration(seconds: 10));
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('a file from a call that ended can still be saved',
      (WidgetTester tester) async {
    final MockApp app = await callWithAda();
    app.chat.messageReceived(receivedChat(
      text: '',
      attachments: [
        ('minutes.pdf', utf8.encode('minutes')),
        ('spam.pdf', utf8.encode('spam')),
      ],
    ));
    app.state.endOfCall();
    await pumpSection(tester, app);
    await waitFor(
        tester, () => shows('Files you save during a call appear here.'));
    expect(find.text('From Ada Lovelace'), findsOneWidget);

    await tester.tap(find.text('Save').first);
    await waitFor(tester, () => shows('Delete All'));
    await tester.tap(find.text('Discard'));
    await settle(tester);

    expect(find.text('Waiting for you'), findsNothing);
    expect(find.text('Attachment: minutes.pdf'), findsOneWidget);
    expect(downloads.savedNames, ['minutes.pdf']);
  });

  testWidgets('saved files can be deleted one at a time or all together',
      (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    await tester.runAsync(() async {
      for (final String name in ['minutes.pdf', 'pier.png', 'notes.txt']) {
        await saveToDownloads(utf8.encode(name), name);
      }
    });
    await pumpSection(tester, app);
    await waitFor(tester, () => shows('Attachment: pier.png'));

    await tester.tap(find.text('Attachment: pier.png'));
    await settle(tester);
    await tester.tap(find.text('Delete'));
    await settle(tester);
    await tester.tap(find.text('Delete').last);
    await waitFor(tester, () => !shows('Attachment: pier.png'));
    expect(downloads.savedNames, ['minutes.pdf', 'notes.txt']);

    await tester.tap(find.text('Delete All'));
    await settle(tester);
    expect(
        find.text('2 files will be deleted from this device.'), findsOneWidget);
    await tester.tap(find.text('Delete All').last);
    await waitFor(
        tester, () => shows('Files you save during a call appear here.'));
    expect(downloads.savedNames, isEmpty);
  });
}
