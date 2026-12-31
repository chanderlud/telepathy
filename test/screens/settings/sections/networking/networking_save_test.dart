import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/screens/settings/sections/networking/networking.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../support/control_finders.dart';
import '../../../../support/native_rust_lib.dart';
import '../../../../support/preferences/refusing_preferences.dart';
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

  testWidgets('a saved form shows the settings as the backend wrote them',
      (WidgetTester tester) async {
    final controller = networkController();
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: StateController(),
      telepathy: FakeTelepathy()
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

    expect(fieldShowing('https://relay.example.com/'), findsOneWidget);
    expect(find.text('Save Changes'), findsNothing);
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('a custom section switched off and on again shows what was saved',
      (WidgetTester tester) async {
    const String relay = 'https://relay-us.iroh.example/';
    final telepathy = FakeTelepathy();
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
    expect(fieldShowing(relay), findsOneWidget);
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
    final telepathy = FakeTelepathy();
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
        expect(fieldShowing(value), findsOneWidget, reason: value);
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
      await tester.enterText(fieldShowing(section.value.first), 'nonsense');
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
      expect(fieldShowing(section.value.first), findsNothing);
      await flip();
      expect(message, findsNothing, reason: section.key);
      expect(fieldShowing(section.value.first), findsOneWidget);
      expect(find.text('Save Changes'), findsNothing);
    }
    expect(telepathy.applied, isEmpty);
  }, skip: kIsWeb);

  testWidgets('settings that cannot be stored say so and stay unsaved',
      (WidgetTester tester) async {
    SharedPreferencesAsyncPlatform.instance = RefusingPreferences()
      ..refused.add('listenPort');
    final telepathy = FakeTelepathy();
    await tester.pumpNetworkSettings(
      controller: networkController(),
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
    final telepathy = FakeTelepathy()..restart = restart.future;
    await tester.pumpNetworkSettings(
      controller: networkController(),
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
    expect(fieldShowing('40199'), findsOneWidget,
        reason: 'the form shows what is saved');
    await tester.pump(const Duration(seconds: 2));
  }, skip: kIsWeb);

  testWidgets('a save that ends after its page closed changes nothing',
      (WidgetTester tester) async {
    for (final bool refused in <bool>[false, true]) {
      final Completer<void> restart = Completer<void>();
      final telepathy = FakeTelepathy()..restart = restart.future;
      if (refused) {
        telepathy.refusal = const NetworkSettingsError(message: 'in a call');
      }
      await tester.pumpNetworkSettings(
        controller: networkController(),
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
      controller: networkController(),
      stateController: StateController(),
      telepathy: FakeTelepathy(),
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
      final controller = networkController();
      final telepathy = FakeTelepathy()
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
      expect(fieldShowing('40199'), findsOneWidget);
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
      final controller = networkController();
      final stateController = StateController()
        ..setSessionManager(ManagerState.failed);
      await tester.pumpNetworkSettings(
        controller: controller,
        stateController: stateController,
        telepathy: FakeTelepathy()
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

  testWidgets('the note of a finished save goes away after two seconds',
      (WidgetTester tester) async {
    await tester.pumpNetworkSettings(
      controller: networkController(),
      stateController: StateController(),
      telepathy: FakeTelepathy(),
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
    final controller = networkController();
    final stateController = StateController();
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: stateController,
      telepathy: FakeTelepathy(),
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
    expect(fieldShowing('40199'), findsOneWidget);
    expect(tester.getSemantics(save), isEnabledControl(true));
  }, skip: kIsWeb);

  testWidgets('a page opened during a save waits for it and shows its result',
      (WidgetTester tester) async {
    for (final bool refused in <bool>[false, true]) {
      final Completer<void> restart = Completer<void>();
      final NetworkSettingsController controller = networkController();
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
      expect(fieldShowing(refused ? '40142' : '40199'), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
    }
  }, skip: kIsWeb);

  testWidgets('a call that starts during a save locks the form until both end',
      (WidgetTester tester) async {
    final Completer<void> restart = Completer<void>();
    final NetworkSettingsController controller = networkController();
    final StateController state = StateController();
    final FakeTelepathy telepathy = FakeTelepathy()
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
    expect(fieldShowing('40199'), findsOneWidget);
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

  testWidgets('a failed save leaves no note of a saved one behind',
      (WidgetTester tester) async {
    final FakeTelepathy telepathy = FakeTelepathy()
      ..refusal = const NetworkSettingsError(message: 'in a call');
    await tester.pumpNetworkSettings(
      controller: networkController(),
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
    final controller = networkController();
    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: StateController(),
      telepathy: FakeTelepathy()..restart = restart.future,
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
    expect(fieldShowing('40199'), findsOneWidget);
    expect(tester.widget<EditableText>(port).readOnly, isFalse);
    expect(tester.getSemantics(relays), isEnabledControl(true));
    await tester.pump(const Duration(seconds: 2));
  }, skip: kIsWeb);
}
