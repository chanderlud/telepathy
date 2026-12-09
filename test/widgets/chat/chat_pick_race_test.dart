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
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/screens/home/home_page.dart';

import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';

/// A picker that stays open until the test chooses a file. It stands in for
/// the platform picker behind FilePicker, which has no implementation in
/// widget tests.
class _HeldPicker extends FilePickerPlatform {
  final Completer<PlatformFile?> _picked = Completer<PlatformFile?>();

  /// Resolves the open picker with [file].
  void choose(PlatformFile file) => _picked.complete(file);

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

/// A chosen file on local disk, the way the desktop pickers report one.
final class _DiskFile extends PlatformFile {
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

/// The attach button opens the file picker and the file is read in the
/// background. A pick that was started in one call must not land in the
/// composer of another.
void main() {
  setUpAll(Harness.loadAppFont);

  late File file;
  late _HeldPicker picker;

  setUp(() {
    final Directory dir = Directory.systemTemp.createTempSync('tp-pick');
    file = File('${dir.path}/budget.pdf')
      ..writeAsBytesSync('%PDF-1.7\n'.codeUnits);
    addTearDown(() => dir.deleteSync(recursive: true));
    picker = _HeldPicker();
    final FilePickerPlatform real = FilePickerPlatform.instance;
    FilePickerPlatform.instance = picker;
    addTearDown(() => FilePickerPlatform.instance = real);
  });

  /// Narrow layout, in a call with [contact], the chat tab open, and the
  /// file picker held open after the attach button was pressed.
  Future<ChatStateController> openPicker(
      WidgetTester tester, Harness harness, FakeContact contact) async {
    setCanvasSize(tester, const Size(400, 800));
    await pumpApp(tester, harness);
    harness.startCallWith(contact);
    await tester.pump(const Duration(milliseconds: 300));
    await tester.tap(find.bySemanticsLabel('Chat'));
    await tester.pumpAndSettle();

    await tester.tap(find.bySemanticsLabel('Attach file'));
    await tester.pump();
    return tester.element(find.byType(HomePage)).read<ChatStateController>();
  }

  /// The picker resolves with the file and the background read finishes.
  Future<void> choose(WidgetTester tester) async {
    await tester.runAsync(() async {
      picker.choose(_DiskFile('budget.pdf', file.path));
      await Future<void>.delayed(const Duration(milliseconds: 500));
    });
    await tester.pumpAndSettle();
  }

  /// Ada hangs up; the pump outlasts the one-second redial cooldown.
  Future<void> hangUp(WidgetTester tester, Harness harness) async {
    harness.stateController.endOfCall();
    await tester.pump(const Duration(seconds: 1));
  }

  testWidgets('a file chosen during the call it was picked in is attached',
      (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    harness.addContact(ada);
    final ChatStateController chat = await openPicker(tester, harness, ada);

    await choose(tester);

    expect(chat.attachments, hasLength(1));
    expect(find.textContaining('budget'), findsOneWidget);
  });

  testWidgets(
      'a file picked in one call is dropped when another contact is calling '
      'by the time it is chosen', (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    final FakeContact grace =
        FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');
    harness
      ..addContact(ada)
      ..addContact(grace);
    final ChatStateController chat = await openPicker(tester, harness, ada);

    await hangUp(tester, harness);
    harness.startCallWith(grace);
    await tester.pump(const Duration(milliseconds: 300));
    await choose(tester);

    expect(chat.attachments, isEmpty,
        reason: 'the file was picked for the call with Ada');
    expect(find.textContaining('budget'), findsNothing);
  });

  testWidgets(
      'a file picked in a call is dropped when the same contact has hung up '
      'and called again', (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final FakeContact ada =
        FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
    harness.addContact(ada);
    final ChatStateController chat = await openPicker(tester, harness, ada);

    await hangUp(tester, harness);
    harness.startCallWith(ada);
    await tester.pump(const Duration(milliseconds: 300));
    await choose(tester);

    expect(chat.attachments, isEmpty,
        reason: 'the file was picked for the earlier call with Ada');
    expect(find.textContaining('budget'), findsNothing);
  });
}
