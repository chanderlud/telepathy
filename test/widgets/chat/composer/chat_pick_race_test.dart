import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

// The file type the picker's platform interface hands out; the app reaches
// it only through file_picker.
// ignore: depend_on_referenced_packages
import 'package:cross_file/cross_file.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/app/app.dart' show navigatorKey;
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/controllers/chat/chat_input_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/screens/home/home_page.dart';

import '../../../support/fake_contact.dart';
import '../../../ui/support.dart';
import '../../home/support/layout_harness.dart';

final FakeContact _ada =
    FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
final FakeContact _grace =
    FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');

/// Stays open until the test chooses a file. The platform picker has no
/// implementation in widget tests.
class _HeldPicker extends FilePickerPlatform {
  final Completer<PlatformFile?> _picked = Completer<PlatformFile?>();

  /// Resolves the open picker with [file].
  void choose(PlatformFile file) => _picked.complete(file);

  void fail(Object error) => _picked.completeError(error);

  @override
  Future<PlatformFile?> pickFile({
    String? dialogTitle,
    String? initialDirectory,
    FileType type = FileType.any,
    List<String>? allowedExtensions,
    Function(FilePickerStatus)? onFileLoading,
    int compressionQuality = 0,
    AndroidOptions androidOptions = const AndroidOptions(),
    DarwinOptions darwinOptions = const DarwinOptions(),
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) =>
      _picked.future;
}

/// A picked file, the way the desktop pickers report one.
base class _DiskFile extends PlatformFile {
  _DiskFile(this.name, this._path);

  @override
  final String name;

  final String _path;

  @override
  Uri get uri => Uri.file(_path);

  @override
  XFile get xFile => XFile(_path);

  @override
  int? lengthSync() => null;

  @override
  Future<int?> length() async => null;

  @override
  Future<Uint8List> readAsBytes() => File(_path).readAsBytes();

  @override
  Stream<Uint8List> readAsByteStream() =>
      File(_path).openRead().map(Uint8List.fromList);
}

/// A file on disk whose content arrives when the test sends it.
final class _HeldFile extends _DiskFile {
  _HeldFile(super.name, super._path);

  final StreamController<Uint8List> content = StreamController<Uint8List>();

  @override
  Stream<Uint8List> readAsByteStream() => content.stream;
}

/// A file whose reported size is more than a message can carry.
final class _LargeFile extends _DiskFile {
  _LargeFile(super.name, super._path);

  @override
  Future<int?> length() async => ChatStateController.maxDraftBytes + 1;
}

/// A file the picker could not place on disk, which has no path.
final class _PathlessFile extends PlatformFile {
  @override
  String get name => 'photo.png';

  @override
  Uri get uri => Uri.parse('content://media/photo/7');

  @override
  XFile get xFile => throw UnsupportedError('The file is not on disk');

  @override
  int? lengthSync() => null;

  @override
  Future<int?> length() async => null;

  @override
  Future<Uint8List> readAsBytes() async => Uint8List(0);

  @override
  Stream<Uint8List> readAsByteStream() => const Stream<Uint8List>.empty();
}

/// Picking a file and reading it are both asynchronous, so either can outlast
/// its call.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(Harness.loadAppFont);

  late File file;
  late FilePickerPlatform realPicker;

  setUp(() {
    final Directory dir = Directory.systemTemp.createTempSync('tp-pick');
    file = File('${dir.path}/budget.pdf')
      ..writeAsBytesSync('%PDF-1.7\n'.codeUnits);
    addTearDown(() => dir.deleteSync(recursive: true));
    realPicker = FilePickerPlatform.instance;
    addTearDown(() => FilePickerPlatform.instance = realPicker);
  });

  /// Call this inside the test. A completer created in setUp belongs to the
  /// real zone, and its completion waits for the real event loop.
  _HeldPicker holdPicker() {
    final _HeldPicker held = _HeldPicker();
    FilePickerPlatform.instance = held;
    return held;
  }

  /// Ada hangs up and [next] calls.
  void switchCall(StateController calls, FakeContact next) {
    calls.endOfCall();
    calls.setPendingContact(next);
    calls.setActiveContact(next);
  }

  /// Lets the read of a picked file finish, which needs real time. Fails when
  /// [done] is still false after thirty seconds.
  Future<void> settleRead(WidgetTester tester, bool Function() done) async {
    for (int i = 0; i < 1500 && !done(); i++) {
      await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 20)));
      await tester.pump();
    }
    expect(done(), isTrue, reason: "the picked file's read did not finish");
  }

  group('through the attach button', () {
    /// Narrow layout, in a call with [contact], the chat tab open, and the
    /// file picker held open after the attach button was pressed.
    Future<ChatStateController> openPicker(
        WidgetTester tester, Harness harness, FakeContact contact,
        {GlobalKey<NavigatorState>? navigatorKey}) async {
      setCanvasSize(tester, const Size(400, 800));
      await tester.pumpWidget(harness.buildApp(navigatorKey: navigatorKey));
      await tester.pump(const Duration(milliseconds: 300));
      harness.startCallWith(contact);
      await tester.pump(const Duration(milliseconds: 300));
      await tester.tap(find.bySemanticsLabel('Chat'));
      await tester.pumpAndSettle();

      await tester.tap(find.bySemanticsLabel('Attach file'));
      await tester.pump();
      return tester.element(find.byType(HomePage)).read<ChatStateController>();
    }

    testWidgets('a chosen file joins the composer of the call it was picked in',
        (WidgetTester tester) async {
      final _HeldPicker picker = holdPicker();
      final Harness harness = await Harness.create();
      harness.addContact(_ada);
      final ChatStateController chat =
          await openPicker(tester, harness, _ada, navigatorKey: navigatorKey);

      picker.choose(_DiskFile('budget.pdf', file.path));
      await settleRead(tester, () => chat.attachments.isNotEmpty);
      await tester.pumpAndSettle();

      expect(chat.attachments.single.$1, startsWith('budget'));
      expect(find.textContaining('budget'), findsOneWidget);
      expect(find.text('Too much for one message'), findsNothing);
    });

    testWidgets(
        'a picker that fails after the call changed shows no error over the '
        'new call', (WidgetTester tester) async {
      final _HeldPicker picker = holdPicker();
      final Harness harness = await Harness.create();
      harness
        ..addContact(_ada)
        ..addContact(_grace);
      await openPicker(tester, harness, _ada, navigatorKey: navigatorKey);

      harness.stateController.endOfCall();
      // Outlasts the one-second pause before calls are allowed again.
      await tester.pump(const Duration(seconds: 1));
      harness.startCallWith(_grace);
      await tester.pump(const Duration(milliseconds: 300));
      expect(find.text('Grace Hopper'), findsOneWidget);

      picker.fail(StateError('The picker lost its window'));
      await tester.pumpAndSettle();

      expect(find.text('Failed to load attachment'), findsNothing,
          reason: 'the failure belongs to the earlier call');
    });
  });

  group('through the pick itself', () {
    late StateController calls;
    late ChatStateController chat;
    late ChatInputController input;
    late _HeldPicker picker;

    setUp(() {
      picker = holdPicker();
      calls = StateController();
      chat = ChatStateController(FakeSoundPlayer(), calls);
      input = ChatInputController(
          chatStateController: chat, focusNode: FocusNode());
    });

    test('a file without a path, as browsers report it, is attached', () async {
      switchCall(calls, _ada);
      final Future<void> picking = input.chooseFile();

      picker.choose(_PathlessFile());
      await picking;
      expect(chat.attachments.single.$1, startsWith('photo'));
      expect(chat.attachments.single.file, isNull);
    });

    test('a file chosen during the call it was picked in is attached',
        () async {
      switchCall(calls, _ada);
      expect(chat.active, isTrue);
      final Future<void> picking = input.chooseFile();

      picker.choose(_DiskFile('budget.pdf', file.path));
      await picking;

      expect(chat.attachments.single.$1, startsWith('budget'));
    });

    test(
        'a file picked in one call is dropped when another contact is '
        'calling by the time it is chosen', () async {
      switchCall(calls, _ada);
      final Future<void> picking = input.chooseFile();

      switchCall(calls, _grace);
      expect(chat.active, isTrue);
      picker.choose(_DiskFile('budget.pdf', file.path));
      await picking;

      expect(chat.attachments, isEmpty,
          reason: 'the file was picked for the call with Ada');
    });

    test(
        'a file picked in a call is dropped when the same contact has hung '
        'up and called again', () async {
      switchCall(calls, _ada);
      final Future<void> picking = input.chooseFile();

      switchCall(calls, _ada);
      expect(chat.active, isTrue);
      picker.choose(_DiskFile('budget.pdf', file.path));
      await picking;

      expect(chat.attachments, isEmpty,
          reason: 'the file was picked for the earlier call with Ada');
    });

    test('a file read in full is dropped when its call ends before it closes',
        () async {
      switchCall(calls, _ada);
      final _HeldFile held = _HeldFile('budget.pdf', file.path);
      final Future<void> picking = input.chooseFile();
      picker.choose(held);
      held.content.add(file.readAsBytesSync());
      await pumpEventQueue();

      switchCall(calls, _grace);
      unawaited(held.content.close());
      await picking;

      expect(chat.attachments, isEmpty,
          reason: 'the file was picked for the call with Ada');
    });
  });

  group('the size limit of a message', () {
    late StateController calls;
    late ChatStateController chat;
    late ChatInputController input;

    setUp(() {
      calls = StateController();
      chat = ChatStateController(FakeSoundPlayer(), calls);
      input = ChatInputController(
          chatStateController: chat, focusNode: FocusNode());
      switchCall(calls, _ada);
    });

    /// Opens the picker and chooses [picked] in it.
    Future<void> pick(PlatformFile picked) {
      final _HeldPicker picker = holdPicker();
      final Future<void> picking = input.chooseFile();
      picker.choose(picked);
      return picking;
    }

    test('a file one byte over it is refused, and one that fills it is kept',
        () async {
      file.writeAsBytesSync(Uint8List(ChatStateController.maxDraftBytes + 1));
      await pick(_DiskFile('archive.zip', file.path));
      expect(chat.attachments, isEmpty);

      file.writeAsBytesSync(Uint8List(ChatStateController.maxDraftBytes));
      await pick(_DiskFile('archive.zip', file.path));
      expect(chat.attachments.single.$2,
          hasLength(ChatStateController.maxDraftBytes));
    });

    test('of two files that fit alone but not together, the first is kept',
        () async {
      final Uint8List content = Uint8List(5 * 1024 * 1024);
      file.writeAsBytesSync(content);
      final _HeldFile first = _HeldFile('first.pdf', file.path);
      final _HeldFile second = _HeldFile('second.pdf', file.path);
      final Future<void> firstPick = pick(first);
      final Future<void> secondPick = pick(second);

      // Both are read in full before either is attached.
      first.content.add(content);
      second.content.add(content);
      await pumpEventQueue();
      unawaited(first.content.close());
      await firstPick;
      unawaited(second.content.close());
      await secondPick;

      expect(chat.attachments.single.$1, startsWith('first'));
    });
  });

  group('a picked file that cannot be attached says why:', () {
    late ChatStateController chat;

    Future<void> pick(WidgetTester tester, PlatformFile picked) async {
      final _HeldPicker picker = holdPicker();
      final StateController calls = StateController();
      chat = ChatStateController(FakeSoundPlayer(), calls);
      final FocusNode focus = FocusNode();
      final ChatInputController input =
          ChatInputController(chatStateController: chat, focusNode: focus);
      addTearDown(calls.dispose);
      addTearDown(chat.dispose);
      addTearDown(focus.dispose);
      await tester.pumpWidget(
          tpTestApp(navigatorKey: navigatorKey, home: const SizedBox()));
      switchCall(calls, _ada);
      await tester.pump(const Duration(seconds: 1));

      final Future<void> picking = input.chooseFile();
      picker.choose(picked);
      await picking;
      await tester.pumpAndSettle();
      expect(chat.attachments, isEmpty);
    }

    testWidgets('it does not fit in a message', (WidgetTester tester) async {
      await pick(tester, _LargeFile('archive.zip', file.path));

      expect(find.text('Too much for one message'), findsOneWidget);
    });
  });

  group('a picked file that is gone from disk by the time it is read', () {
    late StateController calls;
    late ChatStateController chat;
    late ChatInputController input;
    late FocusNode focus;
    late _HeldPicker picker;

    setUp(() {
      calls = StateController();
      chat = ChatStateController(FakeSoundPlayer(), calls);
      focus = FocusNode();
      input = ChatInputController(chatStateController: chat, focusNode: focus);
    });

    tearDown(() {
      input.dispose();
      focus.dispose();
      chat.dispose();
      calls.dispose();
    });

    /// The screen a failure is reported on, in a call with Ada and the
    /// platform picker held open.
    Future<void> boot(WidgetTester tester) async {
      picker = holdPicker();
      await tester.pumpWidget(
          tpTestApp(navigatorKey: navigatorKey, home: const SizedBox()));
      switchCall(calls, _ada);
      await tester.pump();
    }

    /// Picks a file that is not on disk and lets the pick reach its read.
    /// Returns whether the pick has settled.
    Future<bool Function()> pickGone(WidgetTester tester) async {
      bool settled = false;
      unawaited(input.chooseFile().then((_) => settled = true));
      picker.choose(_DiskFile('gone.pdf', '${file.path}.missing'));
      // This frame resumes the pick up to its read, so a call change that
      // follows cannot cut it off before anything is read.
      await tester.pump();
      return () => settled;
    }

    testWidgets('is reported over the call it was picked in',
        (WidgetTester tester) async {
      await boot(tester);
      final bool Function() settled = await pickGone(tester);

      await settleRead(tester, settled);
      await tester.pumpAndSettle();

      expect(find.text('Failed to load attachment'), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets(
        'is not reported over the call that replaced the one it was picked '
        'in', (WidgetTester tester) async {
      await boot(tester);
      final bool Function() settled = await pickGone(tester);
      // Grace's call replaces Ada's after the pick has reached its read.
      switchCall(calls, _grace);
      expect(chat.active, isTrue);

      await settleRead(tester, settled);
      await tester.pumpAndSettle();

      expect(find.text('Failed to load attachment'), findsNothing,
          reason: 'the failure belongs to the earlier call');
      await tester.pump(const Duration(seconds: 1));
    });
  });
}
