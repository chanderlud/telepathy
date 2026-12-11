import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/app_shell_harness.dart';
import '../../../widgets/home/support/layout_harness.dart';

const TargetPlatformVariant _desktop = TargetPlatformVariant(
    <TargetPlatform>{TargetPlatform.linux, TargetPlatform.macOS});

/// Whether the menu row showing [label] has keyboard focus.
bool _focused(WidgetTester tester, String label) => Focus.of(
      tester.element(find.descendant(
          of: find.byType(TpMenuPanel), matching: find.text(label))),
    ).hasPrimaryFocus;

Future<void> _key(WidgetTester tester, LogicalKeyboardKey key) async {
  await tester.sendKeyEvent(key);
  await tester.pumpAndSettle();
}

/// Menu type-ahead takes a label prefix over a word prefix, whatever the
/// row order, so adding word matching did not move the rows a prefix
/// used to reach.
void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets('a label prefix wins over a word prefix in the next row',
      (WidgetTester tester) async {
    final List<String> picked = <String>[];
    await pumpInShell(
      tester,
      Center(
        child: TpSelect<String>(
          label: 'Action',
          value: 'zoom',
          onSelected: picked.add,
          items: const <TpSelectItem<String>>[
            TpSelectItem(value: 'zoom', label: 'Zoom settings'),
            TpSelectItem(value: 'preview', label: 'Preview Zoom'),
          ],
        ),
      ),
    );
    await tester.tap(find.byType(TpSelect<String>));
    await tester.pumpAndSettle();
    await _key(tester, LogicalKeyboardKey.home);

    // The search starts after the focused first row, so the cycle meets
    // "Preview Zoom", which has a word starting with "z", before "Zoom
    // settings", which starts with it.
    await _key(tester, LogicalKeyboardKey.keyZ);
    expect(_focused(tester, 'Zoom settings'), isTrue,
        reason: 'a label prefix outranks a word prefix in a later row');
    await _key(tester, LogicalKeyboardKey.enter);

    expect(picked, <String>['zoom']);
  }, variant: _desktop);

  testWidgets(
      'a repeated character reaches every matching row, label starts '
      'first', (WidgetTester tester) async {
    final List<String> picked = <String>[];
    await pumpInShell(
      tester,
      Center(
        child: TpSelect<String>(
          label: 'Zoom',
          value: 'zoom',
          onSelected: picked.add,
          items: const <TpSelectItem<String>>[
            TpSelectItem(value: 'zoom', label: 'Zoom settings'),
            TpSelectItem(value: 'preview', label: 'Preview Zoom'),
            TpSelectItem(value: 'zoom-out', label: 'Zoom out'),
          ],
        ),
      ),
    );
    await tester.tap(find.byType(TpSelect<String>));
    await tester.pumpAndSettle();
    await _key(tester, LogicalKeyboardKey.home);

    // From the first row the next label start comes first.
    await _key(tester, LogicalKeyboardKey.keyZ);
    expect(_focused(tester, 'Zoom out'), isTrue);
    // Then the row that only has a word starting with the character.
    await _key(tester, LogicalKeyboardKey.keyZ);
    expect(_focused(tester, 'Preview Zoom'), isTrue,
        reason: 'a word-only row must be reachable by repeating');
    await _key(tester, LogicalKeyboardKey.keyZ);
    expect(_focused(tester, 'Zoom settings'), isTrue);
  }, variant: _desktop);
}
