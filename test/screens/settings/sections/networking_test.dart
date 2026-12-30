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
import 'package:telepathy/app.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/screens/settings/sections/networking.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/control_finders.dart';
import '../../../support/mock_app.dart';
import '../../../support/native_rust_lib.dart';
import '../../../support/test_page.dart';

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

  testWidgets(
    'Web hides unsupported network fields and retains supported controls',
    (WidgetTester tester) async {
      await tester.pumpNetworkSettings(
        controller: _controller(),
        stateController: StateController(),
        telepathy: _FakeTelepathy(),
      );

      expect(find.text('Bind Addresses'), findsNothing);
      expect(find.text('Listen Port'), findsNothing);
      expect(find.text('Use Custom DNS'), findsNothing);
      expect(find.text('Use Custom Relays'), findsOneWidget);
      expect(find.text('Use Custom Pkarr Relay'), findsOneWidget);
    },
    skip: !kIsWeb,
  );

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
    if (refusal case final NetworkSettingsError error) throw error;
    for (final String address in settings.bindAddresses) {
      if (InternetAddress.tryParse(address) == null) {
        throw NetworkSettingsError(
          field: NetworkSettingsField.bindAddresses,
          message: 'invalid IP literal: $address',
        );
      }
    }
    await restart;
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
