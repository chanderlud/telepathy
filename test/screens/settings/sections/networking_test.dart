import 'dart:async';
import 'dart:io' show InternetAddress;
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/screens/settings/sections/networking.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/control_finders.dart';
import '../../../support/test_page.dart';

void main() {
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
    // Start from a known good network config. The user is going to
    // change the listen port AND introduce an invalid bind address.
    // The save must fail (so we should see the error) and the Save
    // button must be re-enabled so the user can retry.
    final controller = _controller();
    final stateController = StateController();
    final telepathy = _FakeTelepathy();

    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: stateController,
      telepathy: telepathy,
    );

    // The form must initially render the listen port and bind
    // addresses in use.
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

    // Modify the listen port and enter an invalid bind address.
    await tester.enterText(
      textFieldLabelled('Listen Port'),
      '40199',
    );
    await tester.enterText(
      textFieldLabelled('Bind Addresses'),
      'not-an-ip, ::1',
    );
    await tester.pump();

    // The dirty check should mark the form as having unsaved changes,
    // which surfaces the Save button.
    final saveButton = buttonOf(find.text('Save Changes'));
    expect(saveButton, findsOneWidget);

    // No error visible yet -- we haven't tried to save.
    expect(
      find.text('Enter at least one bind address'),
      findsNothing,
    );

    // The form does not check the addresses themselves. The backend refuses them.
    await tester.tap(saveButton);
    // Pump the future returned by saveChanges() and let the
    // setState-driven rebuild settle.
    await tester.pump();
    await tester.pump();

    // The error from the backend must be visible to the user.
    expect(
      find.text('invalid IP literal: not-an-ip'),
      findsOneWidget,
      reason: 'failed save must surface the backend error on the form',
    );

    // The form is still dirty (the save did not stick), so the Save
    // button is still rendered -- and crucially, it must be ENABLED
    // so the user can retry. The previous bug left `_isSaving = true`
    // on this branch, which disabled the button forever.
    expect(saveButton, findsOneWidget);
    // Check the enabled state the button reports to assistive
    // technology, which follows whether a click would be handled.
    expect(
      tester.getSemantics(saveButton),
      isEnabledControl(true),
      reason:
          'Save button must be re-enabled after a failed save so the user can retry',
    );
  });

  testWidgets(
      'a DNS endpoint the backend refuses is shown under the DNS Endpoint '
      'input', (WidgetTester tester) async {
    // The form accepts this endpoint, and the backend does not.
    final controller = _controller();
    final stateController = StateController();
    final telepathy = _FakeTelepathy()
      ..refusal = const NetworkSettingsError(
        field: NetworkSettingsField.dnsEndpoint,
        message: 'invalid dns endpoint: 127.0.0.1:not-a-port',
      );

    await tester.pumpNetworkSettings(
      controller: controller,
      stateController: stateController,
      telepathy: telepathy,
    );

    // Enable custom DNS and enter a syntactically valid host:port
    // endpoint, plus the trailing-dot origin domain.
    // The switch for the DNS section is the one that shares a
    // parent Row with the "Use Custom DNS" label. We locate it that
    // way because the layout's right-aligned switches can land just
    // past the hit-test boundary of the parent scroll view, so a
    // blind positional switch tap misses.
    final dnsSwitch = toggleIn(find.ancestor(
      of: find.text('Use Custom DNS'),
      matching: find.byType(Row),
    ));
    expect(dnsSwitch, findsOneWidget);
    await tester.ensureVisible(dnsSwitch);
    await tester.pumpAndSettle();
    await tester.tap(dnsSwitch, warnIfMissed: false);
    await tester.pumpAndSettle();
    // Sanity check: the DNS fields only render when the custom-DNS
    // toggle is ON. If the tap missed, the fields will not be in
    // the tree and the subsequent `enterText` calls would target
    // nothing.
    expect(textFieldLabelled('DNS Endpoint'), findsOneWidget);
    await tester.enterText(
      textFieldLabelled('DNS Endpoint'),
      '127.0.0.1:5353',
    );
    await tester.enterText(
      textFieldLabelled('DNS Origin Domain'),
      '_iroh.example.com.',
    );
    await tester.pump();

    final saveButton = buttonOf(find.text('Save Changes'));
    expect(saveButton, findsOneWidget);
    await tester.ensureVisible(saveButton);
    await tester.pumpAndSettle();

    await tester.tap(saveButton, warnIfMissed: false);
    await tester.pump();
    await tester.pump();

    expect(
      find.text('invalid dns endpoint: 127.0.0.1:not-a-port'),
      findsOneWidget,
      reason: 'the message belongs under the DNS Endpoint input',
    );

    expect(
      find.textContaining('Backend error:'),
      findsNothing,
      reason: 'a field is to blame, so nothing shows above the form',
    );

    // The Save button must be re-enabled for retry, exactly as for
    // the bind-addresses failure above.
    expect(
      tester.getSemantics(saveButton),
      isEnabledControl(true),
      reason:
          'Save button must be re-enabled after a typed DNS endpoint error so the user can retry',
    );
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
  // Wider than the 650px breakpoint so the inputs render in two
  // columns; the breakpoint logic is only cosmetic, but the value is
  // used by the build layout to keep the test stable.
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
  Future<PreparedIdentitySwitch> prepareIdentitySwitch({
    required List<int> targetKey,
    required List<Contact> targetContacts,
  }) async =>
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
      {required List<int> key, required List<Contact> contacts}) async {}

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
}
