import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/screens/settings/logs.dart';

import '../../support/control_finders.dart';
import '../../support/test_page.dart';
import '../../ui/components/text/support/clipboard.dart';

final List<Log> _session = <Log>[
  Log('Session manager started', 'info', DateTime(2026, 12, 6, 9, 41, 7)),
  Log('Connected to mock-peer-ada via 192.168.1.42:4160', 'info',
      DateTime(2026, 12, 6, 9, 41, 9, 312)),
  Log('Relay usw1-1.relay.iroh.network selected for mock-peer-grace', 'debug',
      DateTime(2026, 12, 6, 9, 41, 10, 48)),
  Log('Failed to open output device "Lautsprecher (Zoë’s Dock)": busy', 'error',
      DateTime(2026, 12, 6, 9, 53, 1, 17)),
];

String _line(Log log) => '${log.time} - ${log.type}: ${log.message}';

Future<TextEditingController> _pumpLogs(WidgetTester tester) async {
  console.logs = List<Log>.of(_session);
  addTearDown(() => console.logs = <Log>[]);
  final TextEditingController search = TextEditingController();
  addTearDown(search.dispose);
  await pumpPageInShell(
    tester,
    SingleChildScrollView(child: LogsSettings(searchController: search)),
    size: const Size(1000, 600),
  );
  await tester.pumpAndSettle();
  return search;
}

void main() {
  testWidgets('search filters log lines case-insensitively', (tester) async {
    final TextEditingController search = await _pumpLogs(tester);
    for (final Log log in _session) {
      expect(find.text(_line(log)), findsOneWidget);
    }

    await tester.enterText(textFieldLabelled('Search'), 'MOCK-PEER');
    await tester.pump();
    expect(search.text, 'MOCK-PEER');
    expect(find.text(_line(_session[1])), findsOneWidget);
    expect(find.text(_line(_session[2])), findsOneWidget);
    expect(find.text(_line(_session[0])), findsNothing);
    expect(find.text(_line(_session[3])), findsNothing);

    await tester.enterText(textFieldLabelled('Search'), 'zoë’s dock');
    await tester.pump();
    expect(find.text(_line(_session[3])), findsOneWidget);
    expect(find.text(_line(_session[0])), findsNothing);

    await tester.enterText(textFieldLabelled('Search'), 'no such entry');
    await tester.pump();
    for (final Log log in _session) {
      expect(find.text(_line(log)), findsNothing);
    }

    await tester.enterText(textFieldLabelled('Search'), '');
    await tester.pump();
    for (final Log log in _session) {
      expect(find.text(_line(log)), findsOneWidget);
    }
  });

  testWidgets('a log line can be selected and copied', (tester) async {
    final MockClipboard clipboard = MockClipboard(tester);
    addTearDown(clipboard.dispose);
    await _pumpLogs(tester);
    final String line = _line(_session[3]);

    await tester.tapAt(tester.getCenter(find.text(line)),
        kind: PointerDeviceKind.mouse);
    await tester.pumpAndSettle();
    for (final LogicalKeyboardKey key in <LogicalKeyboardKey>[
      LogicalKeyboardKey.keyA,
      LogicalKeyboardKey.keyC,
    ]) {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyEvent(key);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.pumpAndSettle();
    }

    expect(clipboard.text, line,
        reason: 'select all stays within the clicked log line');
  }, variant: TargetPlatformVariant.only(TargetPlatform.linux));
}
