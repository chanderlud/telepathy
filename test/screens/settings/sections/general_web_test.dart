@TestOn('browser')
library;

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/calls/microphone_permission.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/screens/settings/sections/audio/audio_settings.dart';
import 'package:telepathy/screens/settings/sections/general.dart';
import 'package:telepathy/screens/settings/sections/networking/networking.dart';
import 'package:telepathy/screens/settings/view.dart';

import '../../../support/control_finders.dart';
import '../../../support/fake_contact.dart';
import '../../../support/mock_app.dart';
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

  testWidgets('the web app leaves the devices to the browser',
      (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    await app.pump(
      tester,
      home: const TestPage(
        child: SingleChildScrollView(
          child: AudioSettings(
              constraints: BoxConstraints(maxWidth: 650, maxHeight: 2000)),
        ),
      ),
    );

    expect(find.text('Input Device'), findsNothing);
    expect(find.text('Output Device'), findsNothing);
    expect(
        tester.getTopLeft(buttonOf(find.text('Sound Test'))).dy -
            tester.getBottomLeft(find.text('Audio Options')).dy,
        lessThan(30),
        reason: 'no gap is left where the selectors would be');
    expect(app.audioDevices.periodicTimer, isNull);
    expect(app.audioDevices.hasLoadedDevices, isFalse,
        reason: 'there is nothing to look up');

    app.state
      ..setAcceptedCall(FakeContact(id: 'riley', contactNickname: 'Riley'), 2)
      ..promotePendingCall();
    await tester.pump();
    expect(
      find.text('Noise suppression and codec changes apply to this call.'),
      findsOneWidget,
    );
    expect(find.text('Input Device'), findsNothing);
    expect(find.text('Output Device'), findsNothing);

    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 3));
  });

  testWidgets('the web app offers the network settings a browser can use',
      (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    await app.pump(
      tester,
      home: const TestPage(
        child: SingleChildScrollView(
          child: NetworkSettingsSection(
              constraints: BoxConstraints(maxWidth: 650)),
        ),
      ),
    );

    expect(find.text('Bind Addresses'), findsNothing);
    expect(find.text('Listen Port'), findsNothing);
    expect(find.text('Use Custom Relays'), findsOneWidget);
    expect(find.text('Use Custom Pkarr Relay'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 3));
  });

  testWidgets('the web app has no overlay and no window to manage',
      (WidgetTester tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.windows;
    final MockApp app = await MockApp.create('empty');
    await app.pump(
      tester,
      home: const TestPage(
        child: SettingsPage(
            constraints: BoxConstraints(maxWidth: 1200, maxHeight: 800)),
      ),
    );
    expect(find.text('Networking'), findsOneWidget);
    expect(find.text('Overlay'), findsNothing);

    await tester.tap(find.text('Audio & Video'));
    await settle(tester);
    expect(find.text('Audio Options'), findsOneWidget);
    expect(find.text('Screenshare Options'), findsNothing,
        reason: 'a browser cannot share the screen through the backend');
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 3));
    debugDefaultTargetPlatformOverride = null;
  });

  test('a phone browser asks for the microphone by itself', () async {
    debugDefaultTargetPlatformOverride = TargetPlatform.android;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    // The permission plugin has no answer here, so asking it would fail.
    await requireMicrophonePermission();
  });

  test('a browser gets the contacts and rooms one write at a time', () async {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
    final _SlowSecureStorage storage = _SlowSecureStorage();
    final ProfilesController profiles = ProfilesController(
        storage: storage,
        options: SharedPreferencesAsync(),
        roomHasher: ({required List<String> peers}) => peers.join('|'))
      ..profiles = <String, Profile>{
        'home': Profile(
          id: 'home',
          nickname: 'Zoë',
          peerId: 'peer-zoë',
          keypair: List<int>.filled(ProfilesController.identityKeyLength, 7),
          contacts: <String, Contact>{},
          rooms: <String, Room>{},
          blocked: <String, String?>{},
          memberVolumes: <String, double>{},
        ),
      };
    addTearDown(profiles.dispose);
    profiles
      ..addRoom('Friday Retro', <String>['peer-ada'])
      ..addRoom('Compilers 101', <String>['peer-grace']);
    await pumpEventQueue();

    profiles.saveNow();
    expect(storage.writes, hasLength(1),
        reason: 'the older one could finish its encryption last');

    storage.encrypted.complete();
    await profiles.settled();
    expect(storage.writes, hasLength(2));
    expect(storage.writes.last, contains('Compilers 101'));
  });
}

/// Secure storage that takes a while to encrypt.
class _SlowSecureStorage extends Fake implements FlutterSecureStorage {
  final Completer<void> encrypted = Completer<void>();
  final List<String> writes = <String>[];

  @override
  Future<void> write({
    required String key,
    required String? value,
    AppleOptions? iOptions,
    AndroidOptions? aOptions,
    LinuxOptions? lOptions,
    WebOptions? webOptions,
    AppleOptions? mOptions,
    WindowsOptions? wOptions,
  }) {
    writes.add(value!);
    return encrypted.future;
  }
}
