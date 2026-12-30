import 'dart:async';
import 'dart:io' show InternetAddress;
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
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/screens/settings/sections/networking/networking.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../support/control_finders.dart';
import '../../../../support/mock_app.dart';
import '../../../../support/native_rust_lib.dart';
import '../../../../support/preferences/refusing_preferences.dart';
import '../../../../support/test_page.dart';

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

  testWidgets(
      'a save with an invalid bind address shows the error and re-enables the '
      'Save button for retry', (WidgetTester tester) async {
    final controller = _controller();
    final stateController = StateController();
    final telepathy = _FakeTelepathy();

    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: stateController,
      telepathy: telepathy,
    );

    expect(
      _fieldShowing('40142'),
      findsOneWidget,
      reason: 'listen port input must render the seeded value',
    );
    expect(
      _fieldShowing('0.0.0.0, ::'),
      findsOneWidget,
      reason: 'bind addresses input must render the seeded values',
    );

    await tester.enterText(
      textFieldLabelled('Listen Port'),
      '40199',
    );
    await tester.enterText(
      textFieldLabelled('Bind Addresses'),
      'not-an-ip, ::1',
    );
    await tester.pump();

    final saveButton = buttonOf(find.text('Save Changes'));
    expect(saveButton, findsOneWidget);

    expect(
      find.text('Enter at least one bind address'),
      findsNothing,
    );

    // The form does not check the addresses themselves. The backend refuses them.
    await tester.tap(saveButton);
    await tester.pump();
    await tester.pump();

    expect(
      find.text('invalid IP literal: not-an-ip'),
      findsOneWidget,
      reason: 'failed save must surface the backend error on the form',
    );

    expect(saveButton, findsOneWidget);
    expect(
      tester.getSemantics(saveButton),
      isEnabledControl(true),
      reason:
          'Save button must be re-enabled after a failed save so the user can retry',
    );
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

    expect(_fieldShowing(relay), findsOneWidget);
    expect(_fieldShowing(pkarr), findsOneWidget);
    expect(find.textContaining('private IP address'), findsNWidgets(2));
    expect(find.text('Use Custom DNS'), findsNothing);
    expect(find.text('Save Changes'), findsNothing);
    expect(await app.options.getStringList('relays'), [relay]);
    expect(await app.options.getString('pkarrRelay'), pkarr);

    await tester.tap(toggleIn(find.ancestor(
        of: find.text('Use Custom Relays'), matching: find.byType(Row))));
    await settle(tester);
    expect(_fieldShowing(relay), findsNothing);
    expect(find.textContaining('private IP address'), findsOneWidget);
    await tester.enterText(
        textFieldLabelled('Pkarr Relay'), 'https://pkarr.example.com');
    await tester.pump();
    expect(find.textContaining('private IP address'), findsNothing);
    expect(find.text('Save Changes'), findsOneWidget);
  });

  testWidgets('both server fields reject public HTTP and accept private HTTP',
      (WidgetTester tester) async {
    final controller = _controller();
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: StateController(),
      telepathy: _FakeTelepathy(),
    );
    for (final label in ['Use Custom Relays', 'Use Custom Pkarr Relay']) {
      final toggle = toggleIn(find.ancestor(
        of: find.text(label),
        matching: find.byType(Row),
      ));
      await tester.ensureVisible(toggle);
      await tester.tap(toggle);
      await tester.pumpAndSettle();
    }

    Future<void> save(String relay, String pkarr) async {
      await tester.enterText(
          textFieldLabelled('Relay URLs'), 'https://relay.example.com\n$relay');
      await tester.enterText(textFieldLabelled('Pkarr Relay'), pkarr);
      await tester.pump();
      final save = buttonOf(find.text('Save Changes'));
      await tester.ensureVisible(save);
      await tester.tap(save);
      await tester.pumpAndSettle();
    }

    await save('http://public.example.com', 'http://pkarr.example.com');
    expect(find.textContaining('Relay 2'), findsOneWidget);
    expect(find.textContaining('private IP address'), findsNWidgets(2));
    expect(controller.networkSettings.relays, isNull);
    expect(controller.networkSettings.pkarrRelay, isNull);
    expect(await controller.options.containsKey('relays'), isFalse);
    expect(await controller.options.containsKey('pkarrRelay'), isFalse);

    await save('http://192.168.4.5:4200', 'http://[fd00::1]:5354');
    expect(controller.networkSettings.relays,
        ['https://relay.example.com', 'http://192.168.4.5:4200']);
    expect(controller.networkSettings.pkarrRelay, 'http://[fd00::1]:5354');
    expect(find.textContaining('private IP address'), findsNothing);
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('a relay the backend refuses is shown under its own input',
      (WidgetTester tester) async {
    for (final (String section, String input, NetworkSettingsField field)
        in <(String, String, NetworkSettingsField)>[
      ('Use Custom Relays', 'Relay URLs', NetworkSettingsField.relays),
      (
        'Use Custom Pkarr Relay',
        'Pkarr Relay',
        NetworkSettingsField.pkarrRelay
      ),
    ]) {
      final String message = 'refused $input';
      await tester.pumpNetworkSettings(
        controller: _controller(),
        stateController: StateController(),
        telepathy: _FakeTelepathy()
          ..refusal = NetworkSettingsError(field: field, message: message),
      );
      final Finder toggle = toggleIn(
          find.ancestor(of: find.text(section), matching: find.byType(Row)));
      await tester.ensureVisible(toggle);
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      await tester.enterText(
          textFieldLabelled(input), 'https://relay.example.com');
      await tester.pump();
      final Finder save = buttonOf(find.text('Save Changes'));
      await tester.ensureVisible(save);
      await tester.tap(save);
      await tester.pumpAndSettle();

      final Finder inputField = find.ancestor(
          of: textFieldLabelled(input), matching: find.byType(TpTextField));
      expect(tester.widget<TpTextField>(inputField).errorText, message);
      expect(find.text(message), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('a saved form shows the settings as the backend wrote them',
      (WidgetTester tester) async {
    final controller = _controller();
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: StateController(),
      telepathy: _FakeTelepathy()
        ..written = const NetworkSettings(
          listenPort: 40142,
          bindAddresses: <String>['0.0.0.0', '::'],
          relays: <String>['https://relay.example.com/'],
        ),
    );
    await tester.tap(toggleIn(find.ancestor(
        of: find.text('Use Custom Relays'), matching: find.byType(Row))));
    await tester.pumpAndSettle();
    await tester.enterText(
        textFieldLabelled('Relay URLs'), 'https://relay.example.com');
    await tester.pump();
    await tester.tap(buttonOf(find.text('Save Changes')));
    await tester.pumpAndSettle();

    expect(_fieldShowing('https://relay.example.com/'), findsOneWidget);
    expect(find.text('Save Changes'), findsNothing);
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets(
      'a refusal that names no setting is shown above the form and under no '
      'field', (WidgetTester tester) async {
    const String reason = 'Cannot restart manager while a call is active';
    final telepathy = _FakeTelepathy()
      ..refusal = const NetworkSettingsError(message: reason);
    await tester.pumpNetworkSettings(
      controller: _controller(),
      stateController: StateController(),
      telepathy: telepathy,
    );
    expect(find.textContaining('cannot be changed during an active call'),
        findsNothing);

    await tester.enterText(textFieldLabelled('Listen Port'), '40143');
    await tester.pump();
    final saveButton = buttonOf(find.text('Save Changes'));
    await tester.ensureVisible(saveButton);
    await tester.pumpAndSettle();
    await tester.tap(saveButton, warnIfMissed: false);
    await tester.pumpAndSettle();

    final Finder bannerText = find.text(
        'Backend error: Failed to save or apply network settings: $reason');
    expect(bannerText, findsOneWidget);
    // The banner reads as an error: danger-tinted error icon, danger text.
    expect(tester.widget<Text>(bannerText).style?.color,
        TpThemeData.dark().colors.dangerText);
    final Finder bannerIcon = find.descendant(
      of: find.ancestor(of: bannerText, matching: find.byType(Row)).first,
      matching: find.byType(TpIcon),
    );
    expect(tester.widget<TpIcon>(bannerIcon).asset, TpIcons.errorCircle);
    expect(tester.widget<TpIcon>(bannerIcon).color,
        TpThemeData.dark().colors.danger);
    expect(find.text(reason), findsNothing, reason: 'no field is to blame');
    expect(tester.getSemantics(saveButton), isEnabledControl(true),
        reason: 'the user can try again');

    telepathy.refusal = null;
    await tester.tap(saveButton, warnIfMissed: false);
    await tester.pumpAndSettle();
    expect(find.text('Settings saved'), findsOneWidget);
    expect(bannerText, findsNothing);
    await tester.pump(const Duration(seconds: 2));
  }, skip: kIsWeb);

  testWidgets('a custom section switched off and on again shows what was saved',
      (WidgetTester tester) async {
    const String relay = 'https://relay-us.iroh.example/';
    final telepathy = _FakeTelepathy();
    final controller =
        NetworkSettingsController(options: SharedPreferencesAsync())
          ..networkSettings = const NetworkSettings(
            listenPort: 40142,
            bindAddresses: <String>['0.0.0.0'],
            relays: <String>[relay],
          );
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: StateController(),
      telepathy: telepathy,
    );
    final Finder relays = toggleIn(find.ancestor(
      of: find.text('Use Custom Relays'),
      matching: find.byType(Row),
    ));

    await tester.tap(relays);
    await tester.pumpAndSettle();
    expect(find.text('Save Changes'), findsOneWidget);
    await tester.tap(relays);
    await tester.pumpAndSettle();
    expect(_fieldShowing(relay), findsOneWidget);
    expect(find.text('Save Changes'), findsNothing,
        reason: 'the form is back to what was saved');

    await tester.tap(relays);
    await tester.pumpAndSettle();
    await tester.tap(buttonOf(find.text('Save Changes')));
    await tester.pumpAndSettle();
    expect(controller.networkSettings.relays, isNull);
    expect(await controller.options.getBool('customRelaysEnabled'), isFalse);
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('every custom section shows what was saved, now and later',
      (WidgetTester tester) async {
    final telepathy = _FakeTelepathy();
    const Map<String, List<String>> saved = <String, List<String>>{
      'Use Custom Relays': <String>['https://relay.example/'],
      'Use Custom Pkarr Relay': <String>['https://pkarr.example/'],
    };
    await tester.pumpNetworkSettings(
      controller: NetworkSettingsController(options: SharedPreferencesAsync())
        ..networkSettings = const NetworkSettings(
          listenPort: 40142,
          bindAddresses: <String>['0.0.0.0'],
          relays: <String>['https://relay.example/'],
          pkarrRelay: 'https://pkarr.example/',
        ),
      stateController: StateController(),
      telepathy: telepathy,
    );
    expect(find.byType(TpTextField), findsNWidgets(4));
    for (final MapEntry<String, List<String>> section in saved.entries) {
      for (final String value in section.value) {
        expect(_fieldShowing(value), findsOneWidget, reason: value);
      }
    }
    expect(find.text('Save Changes'), findsNothing);
    expect(find.text('Settings saved'), findsNothing);
    expect(find.textContaining('offline'), findsNothing);

    for (final MapEntry<String, List<String>> section in saved.entries) {
      final Finder toggle = toggleIn(find.ancestor(
          of: find.text(section.key), matching: find.byType(Row)));
      Future<void> flip() async {
        await tester.ensureVisible(toggle);
        await tester.pumpAndSettle();
        await tester.tap(toggle, warnIfMissed: false);
        await tester.pumpAndSettle();
      }

      // A refused value leaves its message, which goes with the section.
      await tester.enterText(_fieldShowing(section.value.first), 'nonsense');
      await tester.pump();
      final Finder save = buttonOf(find.text('Save Changes'));
      await tester.ensureVisible(save);
      await tester.pumpAndSettle();
      await tester.tap(save, warnIfMissed: false);
      await tester.pumpAndSettle();
      final Finder message = find.textContaining('private IP address');
      expect(message, findsOneWidget, reason: section.key);
      await flip();
      expect(message, findsNothing);
      expect(_fieldShowing(section.value.first), findsNothing);
      await flip();
      expect(message, findsNothing, reason: section.key);
      expect(_fieldShowing(section.value.first), findsOneWidget);
      expect(find.text('Save Changes'), findsNothing);
    }
    expect(telepathy.applied, isEmpty);
  }, skip: kIsWeb);

  testWidgets('settings that cannot be stored say so and stay unsaved',
      (WidgetTester tester) async {
    SharedPreferencesAsyncPlatform.instance = RefusingPreferences()
      ..refused.add('listenPort');
    final telepathy = _FakeTelepathy();
    await tester.pumpNetworkSettings(
      controller: _controller(),
      stateController: StateController(),
      telepathy: telepathy,
    );
    await tester.enterText(textFieldLabelled('Listen Port'), '40199');
    await tester.pump();
    await tester.tap(buttonOf(find.text('Save Changes')));
    await tester.pumpAndSettle();

    expect(find.textContaining('Failed to save or apply network settings'),
        findsOneWidget);
    expect(telepathy.applied, isEmpty);
    expect(tester.getSemantics(buttonOf(find.text('Save Changes'))),
        isEnabledControl(true));
  }, skip: kIsWeb);

  testWidgets('a second save while one runs is ignored',
      (WidgetTester tester) async {
    final Completer<void> restart = Completer<void>();
    final telepathy = _FakeTelepathy()..restart = restart.future;
    await tester.pumpNetworkSettings(
      controller: _controller(),
      stateController: StateController(),
      telepathy: telepathy,
    );
    await tester.enterText(textFieldLabelled('Listen Port'), ' 40199 ');
    await tester.pump();
    final NetworkSettingsSectionState form =
        tester.state(find.byType(NetworkSettingsSection));

    unawaited(form.saveChanges());
    unawaited(form.saveChanges());
    await tester.pump();
    restart.complete();
    await tester.pumpAndSettle();

    expect(telepathy.applied.single.listenPort, 40199);
    expect(_fieldShowing('40199'), findsOneWidget,
        reason: 'the form shows what is saved');
    await tester.pump(const Duration(seconds: 2));
  }, skip: kIsWeb);

  testWidgets('a save that ends after its page closed changes nothing',
      (WidgetTester tester) async {
    for (final bool refused in <bool>[false, true]) {
      final Completer<void> restart = Completer<void>();
      final telepathy = _FakeTelepathy()..restart = restart.future;
      if (refused) {
        telepathy.refusal = const NetworkSettingsError(message: 'in a call');
      }
      await tester.pumpNetworkSettings(
        controller: _controller(),
        stateController: StateController(),
        telepathy: telepathy,
      );
      await tester.enterText(textFieldLabelled('Listen Port'), '40199');
      await tester.pump();
      await tester.tap(buttonOf(find.text('Save Changes')));
      await tester.pump();
      await tester.pumpWidget(const SizedBox());
      restart.complete();
      await tester.pump(const Duration(seconds: 3));
      expect(tester.takeException(), isNull);
    }

    await tester.pumpNetworkSettings(
      controller: _controller(),
      stateController: StateController(),
      telepathy: _FakeTelepathy(),
    );
    await tester.enterText(textFieldLabelled('Listen Port'), '40199');
    await tester.pump();
    await tester.tap(buttonOf(find.text('Save Changes')));
    await tester.pump();
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 3));
    expect(tester.takeException(), isNull,
        reason: 'the note of a finished save goes with the page');
  }, skip: kIsWeb);

  testWidgets(
    'a refused restart puts the previous settings back and keeps the input '
    'as unsaved',
    (WidgetTester tester) async {
      final controller = _controller();
      final telepathy = _FakeTelepathy()
        ..refusal = const NetworkSettingsError(
          message: 'Cannot restart manager while a call is active',
        );
      await tester.pumpNetworkSettings(
        controller: controller,
        stateController: StateController(),
        telepathy: telepathy,
      );

      await tester.enterText(textFieldLabelled('Listen Port'), '40199');
      await tester.pump();
      await tester.tap(buttonOf(find.text('Save Changes')));
      await tester.pumpAndSettle();

      expect(controller.networkSettings.listenPort, 40142);
      expect(await controller.options.getInt('listenPort'), 40142);
      expect(
        find.textContaining('Cannot restart manager while a call is active'),
        findsOneWidget,
      );
      expect(_fieldShowing('40199'), findsOneWidget);
      expect(
        tester.getSemantics(buttonOf(find.text('Save Changes'))),
        isEnabledControl(true),
      );

      // The call is over, and the same input can be saved.
      telepathy.refusal = null;
      await tester.tap(buttonOf(find.text('Save Changes')));
      await tester.pump();
      await tester.pump();

      expect(controller.networkSettings.listenPort, 40199);
      expect(find.text('Settings saved'), findsOneWidget);
      await tester.pump(const Duration(seconds: 2));
    },
    skip: kIsWeb,
  );

  testWidgets(
    'settings that cannot connect are saved and shown as offline until they do',
    (WidgetTester tester) async {
      final controller = _controller();
      final stateController = StateController()
        ..setSessionManager(ManagerState.failed);
      await tester.pumpNetworkSettings(
        controller: controller,
        stateController: stateController,
        telepathy: _FakeTelepathy()
          ..connectionError = 'Session manager setup failed',
      );

      await tester.enterText(textFieldLabelled('Listen Port'), '40199');
      await tester.pump();
      await tester.tap(buttonOf(find.text('Save Changes')));
      await tester.pumpAndSettle();

      expect(controller.networkSettings.listenPort, 40199);
      expect(await controller.options.getInt('listenPort'), 40199);
      expect(find.text('Save Changes'), findsNothing,
          reason: 'nothing is left to save or to discard');
      final Finder offline = find.textContaining('Telepathy is offline');
      expect(offline, findsOneWidget);

      stateController.setSessionManager(ManagerState.active);
      await tester.pump();
      expect(offline, findsNothing);
      await tester.pump(const Duration(seconds: 2));
    },
    skip: kIsWeb,
  );

  group('the form refuses, before the backend is asked,', () {
    late _FakeTelepathy telepathy;

    Future<void> open(WidgetTester tester) async {
      telepathy = _FakeTelepathy();
      await tester.pumpNetworkSettings(
        controller: _controller(),
        stateController: StateController(),
        telepathy: telepathy,
      );
    }

    Future<void> switchOn(WidgetTester tester, String label) async {
      final Finder toggle = toggleIn(
          find.ancestor(of: find.text(label), matching: find.byType(Row)));
      await tester.ensureVisible(toggle);
      await tester.pumpAndSettle();
      await tester.tap(toggle, warnIfMissed: false);
      await tester.pumpAndSettle();
    }

    Future<void> save(WidgetTester tester) async {
      final Finder button = buttonOf(find.text('Save Changes'));
      await tester.ensureVisible(button);
      await tester.pumpAndSettle();
      await tester.tap(button, warnIfMissed: false);
      await tester.pumpAndSettle();
    }

    Future<void> enterAndSave(
        WidgetTester tester, String label, String value) async {
      await tester.ensureVisible(textFieldLabelled(label));
      await tester.enterText(textFieldLabelled(label), value);
      await tester.pump();
      await save(tester);
    }

    /// Enters each value and checks the message the form answers a save with.
    Future<void> expectRefused(WidgetTester tester, String label,
        Map<String, String> messageByValue) async {
      for (final MapEntry<String, String> entry in messageByValue.entries) {
        await enterAndSave(tester, label, entry.key);
        expect(find.text(entry.value), findsOneWidget,
            reason: '"${entry.key}" in $label');
      }
      expect(telepathy.applied, isEmpty);
    }

    testWidgets('a listen port that is no port', (WidgetTester tester) async {
      await open(tester);
      await expectRefused(tester, 'Listen Port', <String, String>{
        '': 'Listen port must be a number',
        'any': 'Listen port must be a number',
        '0x50': 'Listen port must be a number',
        '-1': 'Listen port must be between 0 and 65535',
        '65536': 'Listen port must be between 0 and 65535',
      });

      await enterAndSave(tester, 'Listen Port', '65535');
      expect(telepathy.applied.single.listenPort, 65535);
      await tester.pump(const Duration(seconds: 2));
      await enterAndSave(tester, 'Listen Port', '0');
      expect(telepathy.applied.last.listenPort, 0);
      await tester.pump(const Duration(seconds: 2));
    }, skip: kIsWeb);

    testWidgets('a list of bind addresses with nothing in it',
        (WidgetTester tester) async {
      await open(tester);
      await expectRefused(tester, 'Bind Addresses', <String, String>{
        ' , ': 'Enter at least one bind address',
      });

      await enterAndSave(tester, 'Bind Addresses', '127.0.0.1 ,, ::1');
      expect(
          telepathy.applied.single.bindAddresses, <String>['127.0.0.1', '::1']);
      await tester.pump(const Duration(seconds: 2));
    }, skip: kIsWeb);

    testWidgets('relay URLs that are missing or are no web addresses',
        (WidgetTester tester) async {
      await open(tester);
      await switchOn(tester, 'Use Custom Relays');
      await save(tester);
      expect(find.text('Enter at least one relay URL'), findsOneWidget);

      await expectRefused(tester, 'Relay URLs', <String, String>{
        'ftp://relay.example': _needsHttps('Relay 1'),
        'https://': _needsHttps('Relay 1'),
        'http://[::1': _needsHttps('Relay 1'),
        'https://a.example\nrelay.example': _needsHttps('Relay 2'),
      });

      await enterAndSave(
          tester, 'Relay URLs', 'https://a.example\n\n http://10.0.0.7:3340 ');
      expect(telepathy.applied.single.relays,
          <String>['https://a.example', 'http://10.0.0.7:3340']);
      await tester.pump(const Duration(seconds: 2));
    });

    testWidgets('a pkarr relay that is missing or is no web address',
        (WidgetTester tester) async {
      await open(tester);
      await switchOn(tester, 'Use Custom Pkarr Relay');
      await save(tester);
      expect(find.text('Pkarr relay is required'), findsOneWidget);

      await expectRefused(tester, 'Pkarr Relay', <String, String>{
        'ftp://pkarr.example': _needsHttps('The Pkarr relay'),
        'https://': _needsHttps('The Pkarr relay'),
        'http://[::1': _needsHttps('The Pkarr relay'),
      });

      await enterAndSave(tester, 'Pkarr Relay', ' https://pkarr.example ');
      expect(telepathy.applied.single.pkarrRelay, 'https://pkarr.example');
      await tester.pump(const Duration(seconds: 2));
    });
  });

  testWidgets('the note of a finished save goes away after two seconds',
      (WidgetTester tester) async {
    await tester.pumpNetworkSettings(
      controller: _controller(),
      stateController: StateController(),
      telepathy: _FakeTelepathy(),
    );

    await tester.enterText(textFieldLabelled('Listen Port'), '40199');
    await tester.pump();
    await tester.tap(buttonOf(find.text('Save Changes')));
    await tester.pump();
    await tester.pump();
    expect(find.text('Settings saved'), findsOneWidget);

    await tester.pump(const Duration(milliseconds: 1999));
    expect(find.text('Settings saved'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 1));
    expect(find.text('Settings saved'), findsNothing);
  }, skip: kIsWeb);

  testWidgets('nothing can be changed or saved during an audio test',
      (WidgetTester tester) async {
    final controller = _controller();
    final stateController = StateController();
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: stateController,
      telepathy: _FakeTelepathy(),
    );
    final Finder port = textFieldLabelled('Listen Port');
    await tester.enterText(port, '40199');
    await tester.pump();

    stateController.setInAudioTest(true);
    await tester.pumpAndSettle();

    expect(find.textContaining('cannot be changed during an active call'),
        findsOneWidget);
    expect(tester.widget<EditableText>(port).readOnly, isTrue);
    final Finder save = buttonOf(find.text('Save Changes'));
    expect(tester.getSemantics(save), isEnabledControl(false));
    await tester.tap(save, warnIfMissed: false);
    await tester.pumpAndSettle();
    expect(controller.networkSettings.listenPort, 40142);

    stateController.setInAudioTest(false);
    await tester.pumpAndSettle();
    expect(_fieldShowing('40199'), findsOneWidget);
    expect(tester.getSemantics(save), isEnabledControl(true));
  }, skip: kIsWeb);

  testWidgets('a page opened during a save waits for it and shows its result',
      (WidgetTester tester) async {
    for (final bool refused in <bool>[false, true]) {
      final Completer<void> restart = Completer<void>();
      final NetworkSettingsController controller = _controller();
      final _FakeTelepathy telepathy = _FakeTelepathy()
        ..restart = restart.future;
      if (refused) {
        telepathy.refusal = const NetworkSettingsError(message: 'in a call');
      }
      Future<void> open() => tester.pumpNetworkSettings(
            controller: controller,
            stateController: StateController(),
            telepathy: telepathy,
          );
      await open();
      final Finder port = textFieldLabelled('Listen Port');
      await tester.enterText(port, '40199');
      await tester.pump();
      await tester.tap(buttonOf(find.text('Save Changes')));
      await tester.pump();
      await tester.pumpWidget(const SizedBox());

      await open();
      expect(tester.widget<EditableText>(port).readOnly, isTrue);
      // A page that is left again before the save ends no longer shows it.
      await tester.pumpWidget(const SizedBox());
      await open();
      restart.complete();
      await tester.pumpAndSettle();

      expect(tester.widget<EditableText>(port).readOnly, isFalse);
      expect(_fieldShowing(refused ? '40142' : '40199'), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
    }
  }, skip: kIsWeb);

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
      final _FakeTelepathy telepathy = _FakeTelepathy()
        ..restart = restart.future;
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
      expect(find.text(_needsHttps('The Pkarr relay')), findsOneWidget);
      await tester.enterText(pkarr, 'https://pkarr.example.com');
      await tester.pump();
      await tester.tap(buttonOf(find.text('Save Changes')));
      await tester.pump();
      await tester.pumpWidget(const SizedBox());

      await open();
      expect(tester.widget<EditableText>(pkarr).readOnly, isTrue);
      expect(_fieldShowing('http://pkarr.example.com'), findsOneWidget,
          reason: 'the save has not ended, so the stored address still shows');
      expect(find.text(_needsHttps('The Pkarr relay')), findsOneWidget);
      restart.complete();
      await tester.pumpAndSettle();

      expect(tester.widget<EditableText>(pkarr).readOnly, isFalse);
      expect(find.text('Save Changes'), findsNothing);
      if (refused) {
        expect(_fieldShowing('http://pkarr.example.com'), findsOneWidget);
        expect(find.text(_needsHttps('The Pkarr relay')), findsOneWidget);
        expect(controller.skippedServers, isTrue);
      } else {
        expect(_fieldShowing('https://pkarr.example.com'), findsOneWidget);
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
    final _FakeTelepathy telepathy = _FakeTelepathy()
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
    expect(_fieldShowing('https://pkarr.example.com'), findsOneWidget);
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
    expect(find.text(_needsHttps('The Pkarr relay')), findsOneWidget);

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

  testWidgets('a call that starts during a save locks the form until both end',
      (WidgetTester tester) async {
    final Completer<void> restart = Completer<void>();
    final NetworkSettingsController controller = _controller();
    final StateController state = StateController();
    final _FakeTelepathy telepathy = _FakeTelepathy()
      ..restart = restart.future
      ..refusal = const NetworkSettingsError(
          message: 'Cannot restart manager while a call is active');
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: state,
      telepathy: telepathy,
    );
    final Finder port = textFieldLabelled('Listen Port');
    await tester.enterText(port, '40199');
    await tester.pump();
    final Finder save = buttonOf(find.text('Save Changes'));
    await tester.tap(save);
    await tester.pump();

    state.setInAudioTest(true);
    await tester.pump();
    expect(find.textContaining('cannot be changed during an active call'),
        findsOneWidget);
    restart.complete();
    await tester.pumpAndSettle();

    expect(find.textContaining('Cannot restart manager'), findsOneWidget);
    expect(_fieldShowing('40199'), findsOneWidget);
    expect(tester.widget<EditableText>(port).readOnly, isTrue);
    expect(tester.getSemantics(save), isEnabledControl(false));
    expect(controller.networkSettings.listenPort, 40142);
    expect(await controller.options.getInt('listenPort'), 40142);

    telepathy.refusal = null;
    state.setInAudioTest(false);
    await tester.pump();
    expect(tester.widget<EditableText>(port).readOnly, isFalse);
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(controller.networkSettings.listenPort, 40199);
    await tester.pump(const Duration(seconds: 2));
  }, skip: kIsWeb);

  testWidgets('a listen port typed with spaces around it is saved',
      (WidgetTester tester) async {
    final NetworkSettingsController controller = _controller();
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: StateController(),
      telepathy: _FakeTelepathy(),
    );
    await tester.enterText(textFieldLabelled('Listen Port'), ' 40199 ');
    await tester.pump();
    await tester.tap(buttonOf(find.text('Save Changes')));
    await tester.pumpAndSettle();

    expect(find.text('Listen port must be a number'), findsNothing);
    expect(controller.networkSettings.listenPort, 40199);
    await tester.pump(const Duration(seconds: 2));
  }, skip: kIsWeb);

  testWidgets(
      'what is typed is checked on Save, and while typing only when servers '
      'wait for a review', (WidgetTester tester) async {
    await tester.pumpNetworkSettings(
      controller: _controller(),
      stateController: StateController(),
      telepathy: _FakeTelepathy(),
    );
    await tester.enterText(textFieldLabelled('Bind Addresses'), ' , ');
    await tester.pump();
    expect(find.text('Enter at least one bind address'), findsNothing);
    await tester.tap(buttonOf(find.text('Save Changes')));
    await tester.pumpAndSettle();
    expect(find.text('Enter at least one bind address'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());

    await tester.pumpNetworkSettings(
      controller: await withSkippedPkarr(),
      stateController: StateController(),
      telepathy: _FakeTelepathy(),
    );
    await tester.enterText(textFieldLabelled('Bind Addresses'), ' , ');
    await tester.pump();
    expect(find.text('Enter at least one bind address'), findsOneWidget);
  }, skip: kIsWeb);

  testWidgets('a failed save leaves no note of a saved one behind',
      (WidgetTester tester) async {
    final _FakeTelepathy telepathy = _FakeTelepathy()
      ..refusal = const NetworkSettingsError(message: 'in a call');
    await tester.pumpNetworkSettings(
      controller: _controller(),
      stateController: StateController(),
      telepathy: telepathy,
    );
    final Finder port = textFieldLabelled('Listen Port');
    await tester.enterText(port, '40199');
    await tester.pump();
    await tester.tap(buttonOf(find.text('Save Changes')));
    await tester.pumpAndSettle();
    expect(find.textContaining('in a call'), findsOneWidget);

    // Back to what is saved, so nothing is left to save.
    await tester.enterText(port, '40142');
    await tester.pump();
    expect(find.text('Save Changes'), findsNothing);
    expect(find.text('Settings saved'), findsNothing);
  }, skip: kIsWeb);

  testWidgets('nothing can be typed or switched while a save runs',
      (WidgetTester tester) async {
    final restart = Completer<void>();
    final controller = _controller();
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: StateController(),
      telepathy: _FakeTelepathy()..restart = restart.future,
    );
    final Finder port = textFieldLabelled('Listen Port');
    final Finder relays = toggleIn(find.ancestor(
      of: find.text('Use Custom Relays'),
      matching: find.byType(Row),
    ));
    await tester.enterText(port, '40199');
    await tester.pump();
    await tester.tap(buttonOf(find.text('Save Changes')));
    await tester.pumpAndSettle();

    expect(tester.widget<EditableText>(port).readOnly, isTrue);
    expect(tester.getSemantics(relays), isEnabledControl(false));

    restart.complete();
    await tester.pumpAndSettle();
    expect(_fieldShowing('40199'), findsOneWidget);
    expect(tester.widget<EditableText>(port).readOnly, isFalse);
    expect(tester.getSemantics(relays), isEnabledControl(true));
    await tester.pump(const Duration(seconds: 2));
  }, skip: kIsWeb);
}

extension on WidgetTester {
  // Wide enough for the two-column layout.
  static const BoxConstraints _testConstraints = BoxConstraints(
    maxWidth: 1200,
    maxHeight: 1000,
  );

  Future<void> pumpNetworkSettings({
    required NetworkSettingsController controller,
    required StateController stateController,
    required Telepathy telepathy,
  }) async {
    return pumpPageInShell(
      this,
      const SingleChildScrollView(
        child: NetworkSettingsSection(constraints: _testConstraints),
      ),
      providers: [
        ChangeNotifierProvider<NetworkSettingsController>.value(
          value: controller,
        ),
        ChangeNotifierProvider<StateController>.value(
          value: stateController,
        ),
        Provider<Telepathy>.value(value: telepathy),
      ],
    );
  }
}

/// What the form says about a [server] it refuses.
String _needsHttps(String server) =>
    '$server needs a valid https:// URL. HTTP is only allowed for localhost or a private IP address.';

/// The text field currently showing [text].
Finder _fieldShowing(String text) => find.byWidgetPredicate(
      (Widget widget) =>
          widget is EditableText && widget.controller.text == text,
      description: 'text field showing "$text"',
    );

/// The real controller, with the settings a user starts from.
NetworkSettingsController _controller() =>
    NetworkSettingsController(options: SharedPreferencesAsync())
      ..networkSettings = const NetworkSettings(
        listenPort: 40142,
        bindAddresses: <String>['0.0.0.0', '::'],
      );

class _FakeTelepathy implements Telepathy {
  /// Why the core does not take the next settings over.
  NetworkSettingsError? refusal;

  /// Why the core cannot connect with settings it took over.
  String? connectionError;

  /// The settings as the core writes them, if that differs from what it was given.
  NetworkSettings? written;

  /// The restart that a save waits for.
  Future<void>? restart;

  /// The settings the core took over, oldest first.
  final List<NetworkSettings> applied = <NetworkSettings>[];

  @override
  bool get isDisposed => false;

  @override
  void dispose() {}

  @override
  bool answerCall({required int promptId, required bool accept}) => false;

  @override
  Future<void> audioTest() async {}

  @override
  ChatMessage buildChat({
    required Contact contact,
    required String text,
    required List<(String, Uint8List)> attachments,
  }) {
    throw UnimplementedError();
  }

  @override
  Future<void> endCall({int? callId}) async {}

  @override
  Future<int?> joinRoom({
    required List<String> memberStrings,
    required StartOperation operation,
  }) async =>
      null;

  @override
  Future<(List<AudioDevice>, List<AudioDevice>)> listDevices() async =>
      (<AudioDevice>[], <AudioDevice>[]);

  @override
  StartOperation newStartOperation() => throw UnimplementedError();

  @override
  void pauseStatistics() {}

  @override
  NetworkSettings networkSettings() => throw UnimplementedError();

  /// Checks the addresses as the core does.
  @override
  Future<AppliedNetworkSettings> applyNetworkSettings(
      {required NetworkSettings settings}) async {
    if (refusal case final NetworkSettingsError error) {
      await restart;
      throw error;
    }
    for (final String address in settings.bindAddresses) {
      if (InternetAddress.tryParse(address) == null) {
        throw NetworkSettingsError(
          field: NetworkSettingsField.bindAddresses,
          message: 'invalid IP literal: $address',
        );
      }
    }
    await restart;
    applied.add(settings);
    return AppliedNetworkSettings(
        settings: written ?? settings, connectionError: connectionError);
  }

  @override
  void setCodecConfig({required CodecConfig config}) {}

  @override
  Future<void> restartManager() async {}

  @override
  Future<PreparedIdentitySwitch> prepareIdentitySwitch(
          {required List<int> targetKey,
          required List<Contact> targetContacts,
          required List<String> targetBlocked}) async =>
      throw UnimplementedError();

  @override
  void resumeStatistics() {}

  @override
  Future<void> sendChat({required ChatMessage message}) async {}

  @override
  void setContactOutputVolume({required Contact contact}) {}

  @override
  void setDeafened({required bool deafened}) {}

  @override
  void setDenoise({required bool denoise}) {}

  @override
  void setEfficiencyMode({required bool enabled}) {}

  @override
  Future<void> setIdentity(
      {required List<int> key,
      required List<Contact> contacts,
      required List<String> blocked}) async {}

  @override
  void updateContact({required Contact contact}) {}

  @override
  Future<void> setInputDevice({String? deviceId}) async {}

  @override
  void setInputVolume({required double decibel}) {}

  @override
  Future<void> setModel({Uint8List? model}) async {}

  @override
  void setMuted({required bool muted}) {}

  @override
  Future<void> setOutputDevice({String? deviceId}) async {}

  @override
  void setOutputVolume({required double decibel}) {}

  @override
  void setPlayCustomRingtones({required bool play}) {}

  @override
  void setRmsThreshold({required double decimal}) {}

  @override
  void setCustomRingtone({Uint8List? ringtone}) {}

  @override
  Future<void> shutdown() async {}

  @override
  Future<int?> startCall({
    required Contact contact,
    required StartOperation operation,
  }) async =>
      null;

  @override
  Future<void> startManager() async {}

  @override
  Future<VideoStartOutcome> requestVideoSource({
    required Contact contact,
    required VideoSource source,
  }) async =>
      const VideoStartOutcome.noSession();

  @override
  Future<VideoStopOutcome> stopVideoSource({
    required VideoSessionIdentity identity,
  }) async =>
      VideoStopOutcome.notFound;

  @override
  Future<void> startSession({required Contact contact}) async {}

  @override
  Future<void> stopSession({required Contact contact}) async {}

  @override
  Future<void> blockPeer({required String peerId}) async {}

  @override
  void unblockPeer({required String peerId}) {}
}
