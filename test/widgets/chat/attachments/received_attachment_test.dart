import 'dart:io';
import 'dart:math' show min;

import 'package:file_picker/file_picker.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/chat/chat_widget.dart';

import '../../../support/control_finders.dart';
import '../../../support/platform/downloads_directory.dart';
import '../../../support/fake_contact.dart';
import '../../home/support/layout_harness.dart';
import '../support/received_chat.dart';

final FakeContact _ada =
    FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');

/// Takes the place of the system's save screen, and keeps what was saved.
class _SavePicker extends FilePickerPlatform {
  final Map<String, String> saved = <String, String>{};

  @override
  Future<Uri?> saveFile({
    required String fileName,
    required Uint8List bytes,
    required String mimeType,
    String? dialogTitle,
    String? initialDirectory,
    Function(FilePickerStatus)? onFileSaving,
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) async {
    saved[fileName] = String.fromCharCodes(bytes);
    return Uri(path: '/sdcard/Download/$fileName');
  }
}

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

    tester
        .element(find.byType(ChatWidget))
        .read<ChatStateController>()
        .messageReceived(receivedChat(
          text: '',
          peerId: _ada.peerId(),
          time: '10:00',
          attachments: [(peerName, Uint8List.fromList('PEER'.codeUnits))],
        ));
    await tester.pumpAndSettle();
  }

  /// Taps [label] and lets the file work behind it finish, which uses the real
  /// file system and so needs real time, until [done] holds.
  Future<void> tapUntil(
      WidgetTester tester, String label, bool Function() done) async {
    await tester.tap(find.text(label).last);
    for (int i = 0; i < 200 && !done(); i++) {
      await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 5)));
      await tester.pump(const Duration(milliseconds: 20));
    }
    expect(done(), isTrue, reason: 'after "$label"');
  }

  Future<void> save(WidgetTester tester) => tapUntil(
      tester,
      'Save',
      () =>
          find.text('Save').evaluate().isEmpty &&
          find.textContaining('Saved').evaluate().isNotEmpty);

  testWidgets('the row of a received file ends in its real extension',
      (WidgetTester tester) async {
    await receive(tester, 'invoice\u202Efdp.exe');

    final Finder name = find.descendant(
        of: find.text('invoicefdp.exe'), matching: find.byType(RichText));
    expect(_visualOrder(tester.renderObject<RenderParagraph>(name)),
        endsWith('.exe'));
    expect(downloads.savedNames, isEmpty);

    await save(tester);
    expect(downloads.savedNames, ['invoicefdp.exe']);
    expect(find.text('Discard'), findsNothing);
  });

  testWidgets('a discarded file is gone and offers nothing',
      (WidgetTester tester) async {
    await receive(tester, 'minutes.pdf');
    expect(find.bySemanticsLabel('Save minutes.pdf'), findsOneWidget);
    await tester.tap(find.text('Discard'));
    await tester.pumpAndSettle();

    expect(find.textContaining('Discarded'), findsOneWidget);
    expect(find.text('Save'), findsNothing);
    expect(downloads.savedNames, isEmpty);
  });

  testWidgets('a file that only claims to be an image is shown as a file',
      (WidgetTester tester) async {
    await receive(tester, 'holiday.png');
    for (int i = 0; i < 20; i++) {
      await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 5)));
      await tester.pump();
    }
    expect(find.bySemanticsLabel('Preview holiday.png'), findsNothing);
    expect(find.bySemanticsLabel('Save holiday.png'), findsOneWidget);
  });

  testWidgets('a file that could not be saved says so and can be tried again',
      (WidgetTester tester) async {
    downloads.available = Future<void>.error(
        const FileSystemException('The Downloads folder is gone'))
      ..ignore();
    await receive(tester, 'minutes.pdf');

    await tapUntil(tester, 'Save',
        () => find.text('Could not save minutes.pdf.').evaluate().isNotEmpty);
    await tester.pumpAndSettle();

    downloads.available = Future<void>.value();
    await save(tester);
    expect(downloads.savedNames, ['minutes.pdf']);
  });

  group('on a phone, tapping a saved file', () {
    late List<MethodCall> calls;
    late Object? Function(MethodCall call) answer;

    setUp(() {
      calls = <MethodCall>[];
      answer = (_) => true;
      const MethodChannel channel = MethodChannel('telepathy/files');
      final TestDefaultBinaryMessenger messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(channel, (MethodCall call) async {
        calls.add(call);
        return answer(call);
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    });

    Future<void> openMenu(WidgetTester tester, String name) async {
      await receive(tester, name);
      await save(tester);
      await tester.tap(find.text(name));
      await tester.pumpAndSettle();
    }

    String savedPath(String name) => p.join(downloads.telepathy.path, name);

    testWidgets('offers its actions, and announces the file as a button',
        (WidgetTester tester) async {
      await openMenu(tester, 'minutes.pdf');

      expect(
          tester
              .widgetList<TpMenuItem>(find.byType(TpMenuItem))
              .map((TpMenuItem item) => item.label),
          ['Open', 'Share', 'Save to', 'Delete']);
      expect(
          tester.getSemantics(buttonOf(find.text('minutes.pdf'))),
          isSemantics(
              isButton: true,
              hasEnabledState: true,
              isEnabled: true,
              hasTapAction: true));
    });

    testWidgets('opens and shares it', (WidgetTester tester) async {
      await openMenu(tester, 'minutes.pdf');
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('minutes.pdf'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Share'));
      await tester.pumpAndSettle();

      expect([for (final MethodCall call in calls) call.method],
          ['open', 'share']);
      for (final MethodCall call in calls) {
        expect((call.arguments as Map)['path'], savedPath('minutes.pdf'));
      }
    });

    testWidgets('says when no app can open it', (WidgetTester tester) async {
      answer = (_) => false;
      await openMenu(tester, 'scan.xyz');
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();

      expect(find.text('No app on this device can open scan.xyz.'),
          findsOneWidget);
    });

    testWidgets('says when the file cannot be opened',
        (WidgetTester tester) async {
      answer = (_) => throw PlatformException(code: 'missing');
      await openMenu(tester, 'minutes.pdf');
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();

      expect(find.text('Could not open minutes.pdf.'), findsOneWidget);
    });

    testWidgets('asks before opening a file that can run code',
        (WidgetTester tester) async {
      await openMenu(tester, 'login.html');
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();
      expect(calls, isEmpty);
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(calls, isEmpty);

      await tester.tap(find.text('login.html'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Open').last);
      await tester.pumpAndSettle();
      expect(calls.single.method, 'open');
    });

    testWidgets('offers to save an app, which Android will not let it install',
        (WidgetTester tester) async {
      final FilePickerPlatform realPicker = FilePickerPlatform.instance;
      addTearDown(() => FilePickerPlatform.instance = realPicker);
      final _SavePicker picker = _SavePicker();
      FilePickerPlatform.instance = picker;

      await openMenu(tester, 'telepathy.apk');
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();
      expect(find.text('Save this app first?'), findsOneWidget);

      await tapUntil(tester, 'Save to', () => picker.saved.isNotEmpty);
      expect(picker.saved, {'telepathy.apk': 'PEER'});
      expect(calls, isEmpty);
    });

    testWidgets('deletes it after asking', (WidgetTester tester) async {
      await openMenu(tester, 'minutes.pdf');
      await tester.tap(find.text('Delete'));
      await tester.pumpAndSettle();
      expect(downloads.savedNames, ['minutes.pdf']);

      await tapUntil(tester, 'Delete',
          () => find.textContaining('Deleted').evaluate().isNotEmpty);
      expect(downloads.savedNames, isEmpty);
    });
  });
}
