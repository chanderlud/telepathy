import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../support/control_finders.dart';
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

  testWidgets(
      'a save with an invalid bind address shows the error and re-enables the '
      'Save button for retry', (WidgetTester tester) async {
    final controller = networkController();
    final stateController = StateController();
    final telepathy = FakeTelepathy();

    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: stateController,
      telepathy: telepathy,
    );

    expect(
      fieldShowing('40142'),
      findsOneWidget,
      reason: 'listen port input must render the seeded value',
    );
    expect(
      fieldShowing('0.0.0.0, ::'),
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

  testWidgets('both server fields reject public HTTP and accept private HTTP',
      (WidgetTester tester) async {
    final controller = networkController();
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: StateController(),
      telepathy: FakeTelepathy(),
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
        controller: networkController(),
        stateController: StateController(),
        telepathy: FakeTelepathy()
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

  testWidgets(
      'a refusal that names no setting is shown above the form and under no '
      'field', (WidgetTester tester) async {
    const String reason = 'Cannot restart manager while a call is active';
    final telepathy = FakeTelepathy()
      ..refusal = const NetworkSettingsError(message: reason);
    await tester.pumpNetworkSettings(
      controller: networkController(),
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

  group('the form refuses, before the backend is asked,', () {
    late FakeTelepathy telepathy;

    Future<void> open(WidgetTester tester) async {
      telepathy = FakeTelepathy();
      await tester.pumpNetworkSettings(
        controller: networkController(),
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
        'ftp://relay.example': needsHttps('Relay 1'),
        'https://': needsHttps('Relay 1'),
        'http://[::1': needsHttps('Relay 1'),
        'https://a.example\nrelay.example': needsHttps('Relay 2'),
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
        'ftp://pkarr.example': needsHttps('The Pkarr relay'),
        'https://': needsHttps('The Pkarr relay'),
        'http://[::1': needsHttps('The Pkarr relay'),
      });

      await enterAndSave(tester, 'Pkarr Relay', ' https://pkarr.example ');
      expect(telepathy.applied.single.pkarrRelay, 'https://pkarr.example');
      await tester.pump(const Duration(seconds: 2));
    });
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

  testWidgets('a listen port typed with spaces around it is saved',
      (WidgetTester tester) async {
    final NetworkSettingsController controller = networkController();
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: StateController(),
      telepathy: FakeTelepathy(),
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
      controller: networkController(),
      stateController: StateController(),
      telepathy: FakeTelepathy(),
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
      telepathy: FakeTelepathy(),
    );
    await tester.enterText(textFieldLabelled('Bind Addresses'), ' , ');
    await tester.pump();
    expect(find.text('Enter at least one bind address'), findsOneWidget);
  }, skip: kIsWeb);
}
