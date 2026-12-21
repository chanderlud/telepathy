import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:super_clipboard/super_clipboard.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/controllers/chat_input_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support/fake_contact.dart';
import '../../ui/support.dart';
import '../home/support/layout_harness.dart';

final FakeContact _ada =
    FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
final FakeContact _grace =
    FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');

/// The start of a PNG, as a pasted image hands it over.
final Uint8List _png =
    Uint8List.fromList(<int>[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);

/// An image on the clipboard, standing in for the native clipboard reader.
class _PngItem implements ClipboardDataReader {
  @override
  List<DataFormat> getFormats(List<DataFormat> allFormats) =>
      allFormats.where((DataFormat f) => f == Formats.png).toList();

  @override
  Future<String?> getSuggestedName() async => 'ada-paste.png';

  @override
  ReadProgress? getFile(
    FileFormat? format,
    AsyncValueChanged<DataReaderFile> onFile, {
    ValueChanged<Object>? onError,
    bool allowVirtualFiles = true,
    bool synthesizeFilesFromURIs = true,
  }) {
    unawaited(Future<void>.value(onFile(_Bytes())));
    return _Done();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Bytes implements DataReaderFile {
  @override
  String? get fileName => 'ada-paste.png';

  @override
  int? get fileSize => _png.length;

  @override
  Future<Uint8List> readAll() async => _png;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Done implements ReadProgress {
  @override
  void cancel() {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// A chat composer whose clipboard read the test holds open.
class _Composer extends StatefulWidget {
  const _Composer({required this.readClipboard});

  final Future<ClipboardReader>? Function() readClipboard;

  @override
  State<_Composer> createState() => _ComposerState();
}

class _ComposerState extends State<_Composer> {
  final StateController calls = StateController();
  final FocusNode focus = FocusNode();
  late final ChatStateController chat =
      ChatStateController(FakeSoundPlayer(), calls);
  late final ChatInputController input = ChatInputController(
    chatStateController: chat,
    focusNode: focus,
    readClipboard: widget.readClipboard,
  );

  @override
  void initState() {
    super.initState();
    input.init();
  }

  @override
  void dispose() {
    input.dispose();
    focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return tpTestApp(
      home: ChangeNotifierProvider<ChatStateController>.value(
        value: chat,
        child: Builder(
          builder: (BuildContext context) => Center(
            child: SizedBox(
              width: 300,
              child: TpTextField.bare(
                controller: chat.messageInput,
                focusNode: focus,
                enabled: context.watch<ChatStateController>().active,
                hint: 'Message',
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Boots the composer in a call with Ada, with the composer focused and a
/// paste whose clipboard read is still open.
Future<(_ComposerState, Completer<ClipboardReader>)> _pasteInAdasCall(
    WidgetTester tester) async {
  final Completer<ClipboardReader> reading = Completer<ClipboardReader>();
  await tester.pumpWidget(_Composer(readClipboard: () => reading.future));
  final _ComposerState rig = tester.state(find.byType(_Composer));
  rig.calls.setPendingContact(_ada);
  rig.calls.setActiveContact(_ada);
  await tester.pump();
  expect(rig.chat.active, isTrue);

  await tester.tap(find.byType(EditableText));
  await tester.pump();
  expect(rig.focus.hasFocus, isTrue, reason: 'the composer has focus');

  await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
  await tester.sendKeyEvent(LogicalKeyboardKey.keyV);
  await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
  await tester.pump();
  expect(reading.isCompleted, isFalse, reason: 'the clipboard is being read');
  return (rig, reading);
}

/// Ada hangs up and [next] calls; the wait outlasts the redial cooldown.
Future<void> _switchCall(
    WidgetTester tester, _ComposerState rig, FakeContact next) async {
  rig.calls.endOfCall();
  await tester.pump(const Duration(seconds: 1));
  rig.calls.setPendingContact(next);
  rig.calls.setActiveContact(next);
  await tester.pump();
  expect(rig.chat.active, isTrue, reason: 'the chat is back in a call');
}

/// The clipboard read that follows Ctrl+V is asynchronous. A paste begun in
/// one call must not land in the composer of another.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('a paste that finishes during its own call is attached',
      (WidgetTester tester) async {
    final (_ComposerState rig, Completer<ClipboardReader> reading) =
        await _pasteInAdasCall(tester);

    reading.complete(ClipboardReader(<ClipboardDataReader>[_PngItem()]));
    await tester.pump();

    expect(rig.chat.attachments.single.$1, startsWith('ada-paste'));
  });

  for (final (String name, FakeContact next) in <(String, FakeContact)>[
    ('a call with another contact', _grace),
    ('a later call with the same contact', _ada),
  ]) {
    testWidgets(
        'a paste begun in one call is dropped when the clipboard is '
        'read during $name', (WidgetTester tester) async {
      final (_ComposerState rig, Completer<ClipboardReader> reading) =
          await _pasteInAdasCall(tester);

      await _switchCall(tester, rig, next);
      reading.complete(ClipboardReader(<ClipboardDataReader>[_PngItem()]));
      await tester.pump();

      expect(rig.chat.attachments, isEmpty,
          reason: 'the paste belonged to the earlier call');
    });
  }
}
