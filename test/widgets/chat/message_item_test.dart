import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/chat/message_item.dart';

import '../../support/test_page.dart';
import '../home/support/layout_harness.dart' show Harness;

const String _longMessage =
    'Heads-up: overlay colours on Windows still look washed out with HDR '
    'enabled. Zoë and Łukasz reproduced it on two monitors, Ångström saw it '
    'only after waking from sleep, and the team in Kyiv says «Привет, у нас '
    'то же самое». Notes and a screenshot are attached; let me know before '
    'the 15:00 review whether we should block the release on it.';

Widget _message(String text, {required bool isSender}) {
  return MessageItem(
    entry: ChatEntry(
      text: text,
      time: '14:06',
      sent: isSender,
      attachments: const <ChatAttachment>[],
    ),
    isSender: isSender,
    onShowAttachmentMenu: (_, __) {},
    onShowImagePreview: (_) {},
    onSaveFile: (_) {},
    onDiscardFile: (_) {},
  );
}

/// The bubble (the decorated container) around [text].
Rect _bubbleOf(WidgetTester tester, String text) {
  return tester.getRect(find
      .ancestor(of: find.text(text), matching: find.byType(Container))
      .first);
}

void main() {
  setUpAll(Harness.loadAppFont);

  for (final isSender in [false, true]) {
    testWidgets(
        'a long ${isSender ? 'sent' : 'received'} message wraps inside its '
        'bubble', (WidgetTester tester) async {
      await pumpPageInShell(
        tester,
        ListView(children: [_message(_longMessage, isSender: isSender)]),
        size: const Size(400, 600),
      );

      // A RenderFlex overflow would also fail the test on its own.
      expect(tester.takeException(), isNull);
      final Rect bubble = _bubbleOf(tester, _longMessage);
      expect(bubble.left, greaterThanOrEqualTo(0));
      expect(bubble.right, lessThanOrEqualTo(400));
      expect(tester.getSize(find.text(_longMessage)).height, greaterThan(100),
          reason: 'the text must wrap onto several lines');
      // The timestamp stays inside the bubble, after the text.
      final Rect time = tester.getRect(find.text('14:06'));
      expect(bubble.contains(time.center), isTrue);
      expect(time.left,
          greaterThan(tester.getRect(find.text(_longMessage)).right - 1));
    });
  }

  testWidgets('short messages keep compact bubbles on their own side',
      (WidgetTester tester) async {
    await pumpPageInShell(
      tester,
      ListView(children: [
        _message('Hey! Still on for 15:00?', isSender: false),
        _message('Yes 👍', isSender: true),
      ]),
      size: const Size(400, 600),
    );

    final Rect received = _bubbleOf(tester, 'Hey! Still on for 15:00?');
    final Rect sent = _bubbleOf(tester, 'Yes 👍');
    expect(received.left, 0);
    expect(received.width, lessThan(300));
    expect(sent.right, 400);
    expect(sent.width, lessThan(150));
  });

  testWidgets('a message of files alone has no empty bubble',
      (WidgetTester tester) async {
    await pumpPageInShell(
      tester,
      MessageItem(
        entry: ChatEntry(
          text: '',
          time: '14:06',
          sent: true,
          attachments: <ChatAttachment>[ChatAttachment('Protokoll März.pdf')],
        ),
        isSender: true,
        onShowAttachmentMenu: (_, __) {},
        onShowImagePreview: (_) {},
        onSaveFile: (_) {},
        onDiscardFile: (_) {},
      ),
      size: const Size(400, 600),
    );

    expect(find.text('Protokoll März.pdf'), findsOneWidget);
    expect(find.byType(TpSelectableText), findsNothing);
    expect(find.text('14:06'), findsOneWidget, reason: 'on the card');
  });

  testWidgets(
      'message text is selectable, with a highlight that stays visible on '
      'the accent-filled sent bubble', (WidgetTester tester) async {
    await pumpPageInShell(
      tester,
      ListView(children: [
        _message('Can you resend the HDR notes?', isSender: false),
        _message('Sure — sending now.', isSender: true),
      ]),
      size: const Size(400, 600),
    );
    final TpColors colors = TpThemeData.dark().colors;

    Color? highlightOf(String text) =>
        DefaultSelectionStyle.of(tester.element(find.text(text)))
            .selectionColor;
    bool selectable(String text) => find
        .ancestor(of: find.text(text), matching: find.byType(SelectableRegion))
        .evaluate()
        .isNotEmpty;

    expect(selectable('Can you resend the HDR notes?'), isTrue);
    expect(selectable('Sure — sending now.'), isTrue);
    expect(highlightOf('Can you resend the HDR notes?'), colors.selection);
    expect(highlightOf('Sure — sending now.'), colors.selectionOnAccent);
    expect(selectable('14:06'), isFalse,
        reason: 'the timestamp is not part of the selectable text');
  });
}
