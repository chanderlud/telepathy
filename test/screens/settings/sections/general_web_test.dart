@TestOn('browser')
library;

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/screens/settings/sections/general.dart';

import '../../../support/test_page.dart';

void main() {
  testWidgets('the web app offers no update check',
      (WidgetTester tester) async {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
    final options = SharedPreferencesAsync();
    final interfaceController = InterfaceController(options: options);
    await interfaceController.init();
    final preferencesController = PreferencesController(options: options);
    await preferencesController.init();

    await pumpPageInShell(
      tester,
      const SingleChildScrollView(
        child: GeneralSettings(constraints: BoxConstraints(maxWidth: 650)),
      ),
      providers: [
        ChangeNotifierProvider<InterfaceController>.value(
            value: interfaceController),
        ChangeNotifierProvider<PreferencesController>.value(
            value: preferencesController),
      ],
    );

    expect(find.text('Revert primary color to default'), findsOneWidget);
    expect(find.text('Check for updates on launch'), findsNothing);
    expect(find.text('Check for updates'), findsNothing);
  });
}
