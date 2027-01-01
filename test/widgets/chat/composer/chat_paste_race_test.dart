import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:super_clipboard/super_clipboard.dart';
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/controllers/chat/chat_input_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/platform/fake_clipboard.dart';
import '../../../support/fake_contact.dart';
import '../../../ui/support.dart';
import '../../home/support/layout_harness.dart';

final FakeContact _ada =
    FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
final FakeContact _grace =
    FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');

/// The start of a PNG, as a pasted image hands it over.
final Uint8List _png =
    Uint8List.fromList(<int>[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);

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

    reading.complete(ClipboardReader(<ClipboardDataReader>[
      FakeClipboardItem.png('ada-paste.png', FakeClipboardFile.of(_png))
    ]));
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
      reading.complete(ClipboardReader(<ClipboardDataReader>[
        FakeClipboardItem.png('ada-paste.png', FakeClipboardFile.of(_png))
      ]));
      await tester.pump();

      expect(rig.chat.attachments, isEmpty,
          reason: 'the paste belonged to the earlier call');
    });
  }

  group('Ctrl+V', () {
    late int reads;
    late Future<ClipboardReader>? Function() answer;

    Future<ClipboardReader> image() async =>
        ClipboardReader(<ClipboardDataReader>[
          FakeClipboardItem.png('pasted.png', FakeClipboardFile.of(_png))
        ]);

    Future<_ComposerState> open(WidgetTester tester) async {
      reads = 0;
      answer = image;
      await tester.pumpWidget(_Composer(readClipboard: () {
        reads += 1;
        return answer();
      }));
      final _ComposerState rig = tester.state(find.byType(_Composer));
      rig.calls.setPendingContact(_ada);
      rig.calls.setActiveContact(_ada);
      await tester.pump();
      return rig;
    }

    Future<void> paste(WidgetTester tester,
        [LogicalKeyboardKey modifier = LogicalKeyboardKey.controlLeft]) async {
      await tester.sendKeyDownEvent(modifier);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyV);
      await tester.sendKeyUpEvent(modifier);
      await tester.pump();
    }

    testWidgets('pastes once while the composer has focus, and not after',
        (WidgetTester tester) async {
      final _ComposerState rig = await open(tester);

      await paste(tester);
      expect(reads, 0, reason: 'the composer has no focus yet');

      await tester.tap(find.byType(EditableText));
      await tester.pump();
      await paste(tester);
      expect(reads, 1);
      expect(rig.chat.attachments, hasLength(1));

      // Losing and regaining focus must not listen twice.
      rig.focus.unfocus();
      await tester.pump();
      await paste(tester);
      expect(reads, 1, reason: 'the composer lost focus');
      rig.focus.requestFocus();
      await tester.pump();
      await paste(tester);
      expect(reads, 2);
      expect(rig.chat.attachments, hasLength(2));

      await tester.pumpWidget(const SizedBox.shrink());
      await paste(tester);
      expect(reads, 2, reason: 'the composer is gone');
    });

    testWidgets('is the only key that reads the clipboard',
        (WidgetTester tester) async {
      final _ComposerState rig = await open(tester);
      await tester.tap(find.byType(EditableText));
      await tester.pump();

      await tester.sendKeyEvent(LogicalKeyboardKey.keyV);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyC);
      // Releasing V after Ctrl went down is not a paste.
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.pump();

      expect(reads, 0);
      expect(rig.chat.attachments, isEmpty);
    });

    testWidgets('can be Cmd+V on Apple platforms', (WidgetTester tester) async {
      final _ComposerState rig = await open(tester);
      await tester.tap(find.byType(EditableText));
      await tester.pump();

      await paste(tester, LogicalKeyboardKey.metaLeft);
      expect(reads, 1);
      expect(rig.chat.attachments, hasLength(1));
    },
        variant: const TargetPlatformVariant(
            <TargetPlatform>{TargetPlatform.macOS, TargetPlatform.iOS}));

    testWidgets('is not the logo key with V elsewhere',
        (WidgetTester tester) async {
      await open(tester);
      await tester.tap(find.byType(EditableText));
      await tester.pump();

      await paste(tester, LogicalKeyboardKey.metaLeft);
      expect(reads, 0);
    },
        variant: const TargetPlatformVariant(
            <TargetPlatform>{TargetPlatform.linux, TargetPlatform.windows}));

    testWidgets('attaches nothing where there is no clipboard',
        (WidgetTester tester) async {
      final _ComposerState rig = await open(tester);
      answer = () => null;
      await tester.tap(find.byType(EditableText));
      await tester.pump();

      await paste(tester);
      expect(reads, 1);
      expect(rig.chat.attachments, isEmpty);
    });

    testWidgets('leaves every other key to the text field',
        (WidgetTester tester) async {
      await open(tester);
      await tester.tap(find.byType(EditableText));
      await tester.pump();

      // A desktop puts a character into the field only when no handler took
      // its key.
      expect(await tester.sendKeyEvent(LogicalKeyboardKey.keyH), isFalse);
      expect(await tester.sendKeyEvent(LogicalKeyboardKey.keyV), isFalse);

      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      expect(await tester.sendKeyDownEvent(LogicalKeyboardKey.keyV), isTrue);
      expect(await tester.sendKeyUpEvent(LogicalKeyboardKey.keyV), isFalse);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    });

    testWidgets('attaches nothing when the clipboard cannot be read',
        (WidgetTester tester) async {
      final _ComposerState rig = await open(tester);
      answer = () => Future<ClipboardReader>.error(
          StateError('another app holds the clipboard'));
      await tester.tap(find.byType(EditableText));
      await tester.pump();

      await paste(tester);
      await tester.pump();

      expect(rig.chat.attachments, isEmpty);
      expect(tester.takeException(), isNull);
    });
  });
}
