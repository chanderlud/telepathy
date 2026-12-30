import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/app/app.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/types.dart';

import '../../../../support/control_finders.dart';
import '../../../../support/mock_app.dart';
import '../../../../support/native_rust_lib.dart';
import 'support/networking_page.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  if (!kIsWeb) {
    setUpAll(initNativeRustLib);
    tearDownAll(RustLib.dispose);
  }

  setUp(() {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  Future<void> launch(WidgetTester tester, MockApp app) async {
    const windowManager = MethodChannel('window_manager');
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        windowManager, (MethodCall call) async => null);
    addTearDown(() => tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(windowManager, null));
    await app.preferences.updateAutomaticUpdateChecks(false);
    app.network.networkSettings = await app.network.loadNetworkSettings();
    // The backend reports the active defaults at startup.
    app.network.networkSettings = app.telepathy.networkSettings();
    await tester.pumpWidget(
        MultiProvider(providers: app.providers, child: const TelepathyApp()));
    await settle(tester);
  }

  testWidgets('startup explains the removal of custom DNS once',
      (WidgetTester tester) async {
    final app = await MockApp.create('empty');
    await app.options.setBool('customDnsEnabled', true);
    await app.options.setString('dnsEndpoint', '1.1.1.1:53');
    await app.options.setString('dnsOriginDomain', 'dns.iroh.example.');
    await launch(tester, app);

    expect(find.textContaining('custom DNS server'), findsOneWidget);
    expect(find.text('Review Settings'), findsNothing);
    await tester.tap(buttonOf(find.text('OK')));
    await settle(tester);
    for (final key in ['customDnsEnabled', 'dnsEndpoint', 'dnsOriginDomain']) {
      expect(await app.options.containsKey(key), isFalse, reason: key);
    }
    expect(await app.options.getBool('automaticUpdateChecks'), isFalse);
    await app.network.loadNetworkSettings();
    expect(app.network.customDnsRemoved, isFalse);
  });

  testWidgets(
      'startup explains skipped servers and opens the saved addresses for editing',
      (WidgetTester tester) async {
    final app = await MockApp.create('empty');
    const relay = 'http://relay.example.com';
    const pkarr = 'http://pkarr.example.com';
    await app.options.setBool('customRelaysEnabled', true);
    await app.options.setStringList('relays', [relay]);
    await app.options.setBool('customPkarrEnabled', true);
    await app.options.setString('pkarrRelay', pkarr);
    await launch(tester, app);

    expect(find.textContaining('custom DNS server'), findsNothing);
    expect(find.textContaining('Settings → Networking'), findsOneWidget);
    expect(find.textContaining('https://'), findsOneWidget);
    await tester.tap(buttonOf(find.text('Review Settings')));
    await settle(tester);

    expect(fieldShowing(relay), findsOneWidget);
    expect(fieldShowing(pkarr), findsOneWidget);
    expect(find.textContaining('private IP address'), findsNWidgets(2));
    expect(find.text('Use Custom DNS'), findsNothing);
    expect(find.text('Save Changes'), findsNothing);
    expect(await app.options.getStringList('relays'), [relay]);
    expect(await app.options.getString('pkarrRelay'), pkarr);

    await tester.tap(toggleIn(find.ancestor(
        of: find.text('Use Custom Relays'), matching: find.byType(Row))));
    await settle(tester);
    expect(fieldShowing(relay), findsNothing);
    expect(find.textContaining('private IP address'), findsOneWidget);
    await tester.enterText(
        textFieldLabelled('Pkarr Relay'), 'https://pkarr.example.com');
    await tester.pump();
    expect(find.textContaining('private IP address'), findsNothing);
    expect(find.text('Save Changes'), findsOneWidget);
  });

  /// A controller after a start that skipped the stored discovery server.
  Future<NetworkSettingsController> withSkippedPkarr() async {
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    await options.setInt('listenPort', 40142);
    await options.setBool('customPkarrEnabled', true);
    await options.setString('pkarrRelay', 'http://pkarr.example.com');
    final NetworkSettingsController controller =
        NetworkSettingsController(options: options);
    controller.networkSettings = await controller.loadNetworkSettings();
    return controller;
  }

  testWidgets(
      'a page opened while skipped servers are being replaced waits for the '
      'save and shows what it left', (WidgetTester tester) async {
    for (final bool refused in <bool>[false, true]) {
      final Completer<void> restart = Completer<void>();
      final NetworkSettingsController controller = await withSkippedPkarr();
      final FakeTelepathy telepathy = FakeTelepathy()..restart = restart.future;
      if (refused) {
        telepathy.refusal = const NetworkSettingsError(message: 'in a call');
      }
      Future<void> open() => tester.pumpNetworkSettings(
            controller: controller,
            stateController: StateController(),
            telepathy: telepathy,
          );
      await open();
      final Finder pkarr = textFieldLabelled('Pkarr Relay');
      expect(find.text(needsHttps('The Pkarr relay')), findsOneWidget);
      await tester.enterText(pkarr, 'https://pkarr.example.com');
      await tester.pump();
      await tester.tap(buttonOf(find.text('Save Changes')));
      await tester.pump();
      await tester.pumpWidget(const SizedBox());

      await open();
      expect(tester.widget<EditableText>(pkarr).readOnly, isTrue);
      expect(fieldShowing('http://pkarr.example.com'), findsOneWidget,
          reason: 'the save has not ended, so the stored address still shows');
      expect(find.text(needsHttps('The Pkarr relay')), findsOneWidget);
      restart.complete();
      await tester.pumpAndSettle();

      expect(tester.widget<EditableText>(pkarr).readOnly, isFalse);
      expect(find.text('Save Changes'), findsNothing);
      if (refused) {
        expect(fieldShowing('http://pkarr.example.com'), findsOneWidget);
        expect(find.text(needsHttps('The Pkarr relay')), findsOneWidget);
        expect(controller.skippedServers, isTrue);
      } else {
        expect(fieldShowing('https://pkarr.example.com'), findsOneWidget);
        expect(find.textContaining('private IP address'), findsNothing);
        expect(controller.skippedServers, isFalse);
      }
      await tester.pumpWidget(const SizedBox());
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
    }
  }, skip: kIsWeb);

  testWidgets(
      'a refused replacement of skipped servers keeps what was typed and what '
      'was stored', (WidgetTester tester) async {
    final NetworkSettingsController controller = await withSkippedPkarr();
    final FakeTelepathy telepathy = FakeTelepathy()
      ..refusal = const NetworkSettingsError(
          field: NetworkSettingsField.pkarrRelay,
          message: 'the discovery server did not answer');
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: StateController(),
      telepathy: telepathy,
    );
    await tester.enterText(
        textFieldLabelled('Pkarr Relay'), 'https://pkarr.example.com');
    await tester.pump();
    final Finder save = buttonOf(find.text('Save Changes'));
    await tester.tap(save);
    await tester.pumpAndSettle();

    expect(find.text('the discovery server did not answer'), findsOneWidget);
    expect(fieldShowing('https://pkarr.example.com'), findsOneWidget);
    expect(tester.getSemantics(save), isEnabledControl(true));
    expect(await controller.options.getString('pkarrRelay'),
        'http://pkarr.example.com',
        reason: 'the next start offers the stored address again');
    expect(controller.skippedServers, isTrue);
    expect(controller.networkSettings.pkarrRelay, isNull);

    // What is typed next is checked again, as before the save.
    await tester.enterText(
        textFieldLabelled('Pkarr Relay'), 'http://pkarr.example.com');
    await tester.pump();
    expect(find.text('the discovery server did not answer'), findsNothing);
    expect(find.text(needsHttps('The Pkarr relay')), findsOneWidget);

    telepathy.refusal = null;
    await tester.enterText(
        textFieldLabelled('Pkarr Relay'), 'https://pkarr.example.com');
    await tester.pump();
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(find.text('Settings saved'), findsOneWidget);
    expect(controller.skippedServers, isFalse);
    expect(await controller.options.getString('pkarrRelay'),
        'https://pkarr.example.com');
    await tester.pump(const Duration(seconds: 2));
  }, skip: kIsWeb);
}
