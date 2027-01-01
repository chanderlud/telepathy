import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/screens/settings/sections/overlay/overlay_settings.dart';

import '../support/platform/downloads_directory.dart';
import '../support/mock_app.dart';
import '../widgets/home/support/layout_harness.dart';

/// Opens every settings section on the provider list the real app uses. A
/// section that reads a type missing from that list throws while building.
void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets('every section in the settings menu opens',
      (WidgetTester tester) async {
    TemporaryDownloads.install();
    final MockApp app = await MockApp.create('demo');
    await app.pump(tester);
    await openSettings(tester);

    for (final (String menuItem, Finder content) in <(String, Finder)>[
      ('General', find.text('Check for updates on launch')),
      ('Audio & Video', find.text('Audio Options')),
      ('Profiles', find.bySemanticsLabel('Create Profile')),
      ('Networking', find.text('Use Custom Relays')),
      ('Received Files', find.text('Saved files')),
      ('View Log', find.text('Search')),
    ]) {
      await tester.tap(find.text(menuItem));
      await settle(tester);
      // The received files are read from a real folder.
      for (int i = 0; i < 200 && content.evaluate().isEmpty; i++) {
        await tester.runAsync(
            () => Future<void>.delayed(const Duration(milliseconds: 5)));
        await tester.pump();
      }
      expect(tester.takeException(), isNull, reason: menuItem);
      expect(content, findsOneWidget, reason: menuItem);
    }
  });

  // The menu lists this section only on Windows.
  testWidgets('the overlay section opens', (WidgetTester tester) async {
    final MockApp app = await MockApp.create('demo');
    await app.pump(tester,
        home: const SingleChildScrollView(child: OverlaySettings()));

    expect(tester.takeException(), isNull);
    expect(find.text('Font Size'), findsOneWidget);
  });
}
