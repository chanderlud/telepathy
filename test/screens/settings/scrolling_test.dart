import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/screens/settings/view.dart';

import '../../support/control_finders.dart';
import '../../support/test_page.dart';
import '../../ui/components/text/support/clipboard.dart';
import '../../ui/support.dart';
import 'sections/profiles/support/profiles_page.dart';

const _phone = Size(390, 720);

Future<void> _pumpLogs(WidgetTester tester, {Size size = _phone}) async {
  console.logs = [
    for (int i = 0; i < 50; i++)
      Log('Relay connection attempt $i', 'info', DateTime(2026, 12, 6, 9, i)),
    Log('Session manager stopped', 'debug', DateTime(2026, 12, 6, 10)),
  ];
  addTearDown(() => console.logs = []);
  await pumpPageInShell(
    tester,
    SettingsPage(
      constraints: BoxConstraints.tight(size),
      initialSection: SettingsSection.logs,
    ),
    size: size,
  );
  await tester.pumpAndSettle();
}

void main() {
  setUpAll(loadNunito);

  testWidgets(
      'dragging and flinging log text scrolls to either end after release',
      (tester) async {
    await _pumpLogs(tester);
    final rows = find.textContaining('Relay connection attempt').hitTestable();
    final first = find.textContaining('connection attempt 0');
    final last = find.textContaining('Session manager stopped');
    for (final filtered in [false, true]) {
      if (filtered) {
        await tester.enterText(textFieldLabelled('Search'), 'Relay');
        await tester.pumpAndSettle();
        expect(last, findsNothing);
      }
      final end =
          filtered ? find.textContaining('connection attempt 49') : last;
      expect(first.hitTestable(), findsOneWidget);
      expect(end.hitTestable(), findsNothing);

      await tester.drag(rows.last, const Offset(0, -200));
      await tester.pumpAndSettle();
      expect(first.hitTestable(), findsNothing);

      await tester.fling(rows.last, const Offset(0, -300), 5000);
      await tester.pumpAndSettle();
      expect(end.hitTestable(), findsOneWidget);

      await tester.fling(rows.first, const Offset(0, 300), 5000);
      await tester.pumpAndSettle();
      expect(first.hitTestable(), findsOneWidget);
    }
  },
      variant: const TargetPlatformVariant(
          {TargetPlatform.iOS, TargetPlatform.android}));

  testWidgets('long pressing filtered log text still offers Copy',
      (tester) async {
    final clipboard = MockClipboard(tester);
    addTearDown(clipboard.dispose);
    await _pumpLogs(tester);
    await tester.enterText(textFieldLabelled('Search'), 'Relay');
    await tester.pumpAndSettle();
    final row = find.textContaining('connection attempt 7');
    await tester.longPressAt(tester.getTopLeft(row) + const Offset(8, 8));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Copy'));
    await tester.pumpAndSettle();
    expect(clipboard.text, '2026');
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

  testWidgets('the mouse wheel over log text scrolls the settings page',
      (tester) async {
    await _pumpLogs(tester, size: const Size(1100, 600));
    final first = find.textContaining('connection attempt 0');
    expect(first.hitTestable(), findsOneWidget);
    await tester.sendEventToBinding(PointerScrollEvent(
      position: tester.getCenter(first),
      scrollDelta: const Offset(0, 240),
    ));
    await tester.pumpAndSettle();
    expect(first.hitTestable(), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.linux));

  testWidgets('dragging a profile scrolls the settings page', (tester) async {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
    final profiles = FakeProfilesController();
    for (int i = 0; i < 20; i++) {
      profiles.addProfile('Work $i');
    }
    await pumpPageInShell(
      tester,
      SettingsPage(
        constraints: BoxConstraints.tight(_phone),
        initialSection: SettingsSection.profiles,
      ),
      size: _phone,
      providers: [
        ChangeNotifierProvider<ProfilesController>.value(value: profiles),
        ChangeNotifierProvider<StateController>(
            create: (_) => StateController()),
        Provider<Telepathy>.value(value: FakeTelepathy()),
      ],
    );
    expect(createProfileButton.hitTestable(), findsNothing);
    await tester.fling(find.text('Work 6'), const Offset(0, -250), 3000);
    await tester.pumpAndSettle();
    expect(createProfileButton.hitTestable(), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));
}
