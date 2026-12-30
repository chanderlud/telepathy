import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:telepathy/core/updates/update_checker.dart';
import 'package:telepathy/core/updates/update_dialog.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:url_launcher_platform_interface/link.dart';
import 'package:url_launcher_platform_interface/url_launcher_platform_interface.dart';

import '../../support/test_page.dart';

void main() {
  testWidgets('update dialog closes with Later', (WidgetTester tester) async {
    final context = await pumpHomeContext(tester);

    final shown = showUpdateAvailableDialog(
      context,
      '0.9.4',
    );
    await tester.pumpAndSettle();
    expect(
        find.text('Telepathy 0.9.4 is available. '
            'Open the release page to download it.'),
        findsOneWidget);
    expect(find.widgetWithText(TpButton, 'View Release'), findsOneWidget);

    await tester.tap(find.widgetWithText(TpButton, 'Later'));
    await tester.pumpAndSettle();
    await shown;
    expect(find.text('Update Available'), findsNothing);
  });

  testWidgets('View Release opens the release page, whatever GitHub answers',
      (WidgetTester tester) async {
    final UrlLauncherPlatform realLauncher = UrlLauncherPlatform.instance;
    final _Browser browser = _Browser();
    UrlLauncherPlatform.instance = browser;
    addTearDown(() => UrlLauncherPlatform.instance = realLauncher);
    final context = await pumpHomeContext(tester);

    final UpdateCheckResult result = await UpdateChecker(
      client: MockClient((_) async => http.Response(
          '{"tag_name":"v2.11.0",'
          '"html_url":"https://telepathy-downloads.example/v2.11.0"}',
          200)),
      installedVersion: () async => '2.10.0',
    ).check();
    unawaited(showUpdateAvailableDialog(context, result.availableVersion!));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TpButton, 'View Release'));
    await tester.pumpAndSettle();

    expect(browser.opened,
        ['https://github.com/chanderlud/telepathy/releases/latest']);
    expect(find.text('Update Available'), findsNothing);
  });
}

/// Stands in for the system browser and records what it is asked to open.
class _Browser extends UrlLauncherPlatform {
  final List<String> opened = <String>[];

  @override
  LinkDelegate? get linkDelegate => null;

  @override
  Future<bool> launchUrl(String url, LaunchOptions options) async {
    opened.add(url);
    return true;
  }
}
