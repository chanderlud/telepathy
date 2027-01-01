import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/app/app.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/screens/settings/sections/general.dart';
import 'package:telepathy/screens/settings/sections/networking/networking.dart';
import 'package:telepathy/screens/settings/view.dart';

import '../support/control_finders.dart';
import '../support/mock_app.dart';
import '../support/native_rust_lib.dart';
import '../support/preferences/refusing_preferences.dart';
import '../widgets/home/support/layout_harness.dart';

const String _publicRelay = 'http://relay.example.com';
const String _publicPkarr = 'http://pkarr.example.com';
const List<String> _dnsKeys = <String>[
  'customDnsEnabled',
  'dnsEndpoint',
  'dnsOriginDomain',
];
const String _title = 'Network Settings Changed';

/// The temporary profile of a start on which secure storage could not be
/// opened.
class _TemporaryProfiles extends ProfilesController {
  _TemporaryProfiles(SharedPreferencesAsync options)
      : super(
            storage: const FlutterSecureStorage(),
            options: options,
            roomHasher: ({required List<String> peers}) => peers.join('|')) {
    profiles = <String, Profile>{
      'temporary': Profile(
        id: 'temporary',
        nickname: 'Default',
        peerId: 'peer-temporary',
        keypair: List<int>.filled(ProfilesController.identityKeyLength, 1),
        contacts: <String, Contact>{},
        rooms: <String, Room>{},
        blocked: <String, String?>{},
        memberVolumes: <String, double>{},
      ),
    };
  }

  @override
  bool get isSessionOnly => true;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(initNativeRustLib);
  setUpAll(Harness.loadAppFont);
  tearDownAll(RustLib.dispose);

  /// What version 2.11 stored for a custom DNS server.
  Future<void> storeCustomDns(SharedPreferencesAsync options) async {
    await options.setBool('customDnsEnabled', true);
    await options.setString('dnsEndpoint', '9.9.9.9:53');
    await options.setString('dnsOriginDomain', 'dns.iroh.example.');
  }

  /// Servers that version 2.11 took and that now need HTTPS.
  Future<void> storePublicHttpServers(SharedPreferencesAsync options) async {
    await options.setBool('customRelaysEnabled', true);
    await options.setStringList('relays', <String>[_publicRelay]);
    await options.setBool('customPkarrEnabled', true);
    await options.setString('pkarrRelay', _publicPkarr);
  }

  Future<bool> anyDnsKey(SharedPreferencesAsync options) async {
    for (final String key in _dnsKeys) {
      if (await options.containsKey(key)) return true;
    }
    return false;
  }

  /// Starts the app as main does once the stored settings are read. A second
  /// call for the same [app] is its next start.
  Future<void> launch(WidgetTester tester, MockApp app,
      {bool privacyChanged = false,
      NetworkSettingsController? network,
      List<SingleChildWidget> more = const <SingleChildWidget>[]}) async {
    const MethodChannel windowManager = MethodChannel('window_manager');
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        windowManager, (MethodCall call) async => null);
    addTearDown(() => tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(windowManager, null));
    await app.preferences.updateAutomaticUpdateChecks(false);
    final NetworkSettingsController settings = network ?? app.network;
    settings.networkSettings = await settings.loadNetworkSettings();
    settings.networkSettings = app.telepathy.networkSettings();
    await tester.pumpWidget(MultiProvider(
      key: UniqueKey(),
      providers: <SingleChildWidget>[
        ...app.providers,
        if (network != null)
          ChangeNotifierProvider<NetworkSettingsController>.value(
              value: network),
        ...more,
      ],
      child: TelepathyApp(privacyChanged: privacyChanged),
    ));
    await settle(tester);
  }

  Future<void> quit(WidgetTester tester) async {
    await tester.pumpWidget(const SizedBox.shrink());
    await settle(tester);
  }

  Future<void> press(WidgetTester tester, String label) async {
    await tester.tap(buttonOf(find.text(label)));
    await settle(tester);
  }

  testWidgets('the notice says which servers are in use meanwhile',
      (WidgetTester tester) async {
    String notice() => tester
        .widget<Text>(find.textContaining('Telepathy no longer uses'))
        .data!;

    // Only the DNS server is gone, and discovery is the default one.
    MockApp app = await MockApp.create('empty');
    await storeCustomDns(app.options);
    await launch(tester, app);
    expect(
        notice(),
        'Telepathy no longer uses your custom DNS server. It already looks up '
        "contacts through n0's default Pkarr relay instead, so contacts that "
        'only your DNS server knew may be offline. You can enter a Pkarr '
        'relay of your own in Settings → Networking.');
    await quit(tester);

    // The user has a discovery server of their own that is still in use.
    app = await MockApp.create('empty');
    await storeCustomDns(app.options);
    await app.options.setBool('customPkarrEnabled', true);
    await app.options.setString('pkarrRelay', 'https://pkarr.example.com');
    const MethodChannel windowManager = MethodChannel('window_manager');
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        windowManager, (MethodCall call) async => null);
    app.network.networkSettings = await app.network.loadNetworkSettings();
    await tester.pumpWidget(MultiProvider(
        key: UniqueKey(),
        providers: app.providers,
        child: const TelepathyApp()));
    await settle(tester);
    expect(
        notice(),
        'Telepathy no longer uses your custom DNS server. It already looks up '
        'contacts through your Pkarr relay instead, so contacts that only '
        'your DNS server knew may be offline.');
    expect(find.text('Review Settings'), findsNothing);
    await quit(tester);

    // Servers were skipped as well.
    app = await MockApp.create('empty');
    await storeCustomDns(app.options);
    await storePublicHttpServers(app.options);
    await launch(tester, app);
    expect(
        notice(),
        'Telepathy no longer uses your custom DNS server. It already looks up '
        "contacts through n0's default Pkarr relay instead, so contacts that "
        'only your DNS server knew may be offline.\n\n'
        'Telepathy skipped saved server addresses that need HTTPS. It already '
        "uses n0's default servers where no valid address remains, so "
        'contacts on your own servers may be offline. In Settings → '
        'Networking, enter https:// addresses or turn off the custom '
        'servers.');
  });

  testWidgets('the notices of a start come one after the other',
      (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    await storeCustomDns(app.options);
    await storePublicHttpServers(app.options);
    app.preferences.customRingtoneLost = true;
    await launch(tester, app, privacyChanged: true, more: <SingleChildWidget>[
      ChangeNotifierProvider<ProfilesController>(
          create: (_) => _TemporaryProfiles(app.options)),
    ]);

    expect(find.text("Profiles Won't Be Saved"), findsOneWidget);
    expect(find.text(_title), findsNothing);
    await press(tester, 'OK');

    expect(find.text('Privacy Policy updated'), findsOneWidget);
    expect(find.text(_title), findsNothing);
    await press(tester, 'Close');

    expect(find.text(_title), findsOneWidget);
    expect(find.textContaining('custom DNS server'), findsOneWidget);
    expect(find.textContaining('need HTTPS'), findsOneWidget);
    expect(find.text('Custom Ringtone Removed'), findsNothing);
    expect(await anyDnsKey(app.options), isTrue,
        reason: 'the notice is not read yet');
    await press(tester, 'Later');

    expect(find.text(_title), findsNothing);
    expect(find.byType(SettingsPage), findsNothing);
    expect(find.text('Custom Ringtone Removed'), findsOneWidget);
    expect(await anyDnsKey(app.options), isFalse);
    expect(await app.options.getStringList('relays'), <String>[_publicRelay]);
    expect(await app.options.getString('pkarrRelay'), _publicPkarr);
  });

  testWidgets(
      'Later leaves the skipped servers for the next start, without the DNS part',
      (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    await storeCustomDns(app.options);
    await storePublicHttpServers(app.options);
    await launch(tester, app);
    await press(tester, 'Later');
    await quit(tester);

    await launch(tester, app);

    expect(find.text(_title), findsOneWidget);
    expect(find.textContaining('custom DNS server'), findsNothing);
    expect(find.textContaining('need HTTPS'), findsOneWidget);
    expect(find.text('Review Settings'), findsOneWidget);
    expect(app.network.networkSettings.relays, isNull,
        reason: 'the default servers are in use meanwhile');
    expect(app.network.networkSettings.pkarrRelay, isNull);
    await press(tester, 'Later');
    expect(find.text(_title), findsNothing);
  });

  testWidgets('an app that ends over the notice shows it again',
      (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    await storeCustomDns(app.options);
    await launch(tester, app);
    expect(find.text(_title), findsOneWidget);

    await quit(tester);
    expect(tester.takeException(), isNull);
    expect(await anyDnsKey(app.options), isTrue);

    await launch(tester, app);
    expect(find.text(_title), findsOneWidget);
    expect(find.text('Later'), findsNothing);
    await press(tester, 'OK');
    expect(await anyDnsKey(app.options), isFalse);

    await quit(tester);
    await launch(tester, app);
    expect(find.text(_title), findsNothing);
  });

  testWidgets('the notice waits while the app is behind another one',
      (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    await storeCustomDns(app.options);
    await launch(tester, app);

    for (final AppLifecycleState state in <AppLifecycleState>[
      AppLifecycleState.inactive,
      AppLifecycleState.hidden,
      AppLifecycleState.paused,
    ]) {
      tester.binding.handleAppLifecycleStateChanged(state);
    }
    await settle(tester);
    expect(await anyDnsKey(app.options), isTrue);
    for (final AppLifecycleState state in <AppLifecycleState>[
      AppLifecycleState.hidden,
      AppLifecycleState.inactive,
      AppLifecycleState.resumed,
    ]) {
      tester.binding.handleAppLifecycleStateChanged(state);
    }
    await settle(tester);

    expect(find.text(_title), findsOneWidget);
    await press(tester, 'OK');
    expect(await anyDnsKey(app.options), isFalse);
  }, variant: TargetPlatformVariant.only(TargetPlatform.android));

  testWidgets('old DNS settings that cannot be removed are reported again',
      (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    final RefusingPreferences store = RefusingPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    final NetworkSettingsController network =
        NetworkSettingsController(options: options)
          ..screenshareConfig = app.network.screenshareConfig
          ..codecConfig = app.network.codecConfig
          ..overlayConfig = app.network.overlayConfig;
    addTearDown(network.dispose);
    await storeCustomDns(options);
    store.refused.add('dnsEndpoint');
    await launch(tester, app, network: network);

    await press(tester, 'OK');
    expect(tester.takeException(), isNull);
    expect(find.text(_title), findsNothing);
    expect(await options.getString('dnsEndpoint'), '9.9.9.9:53');

    await quit(tester);
    await launch(tester, app, network: network);
    expect(find.text(_title), findsOneWidget);
    store.refused.clear();
    await press(tester, 'OK');
    expect(await anyDnsKey(options), isFalse);
  });

  testWidgets('a notice that is tapped away counts as read',
      (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    await storeCustomDns(app.options);
    await storePublicHttpServers(app.options);
    await launch(tester, app);

    await tester.tapAt(const Offset(4, 4));
    await settle(tester);

    expect(find.text(_title), findsNothing);
    expect(find.byType(SettingsPage), findsNothing);
    expect(await anyDnsKey(app.options), isFalse);
  });

  testWidgets(
      'Review Settings opens the networking form, and what else there is to '
      'say waits for the way back', (WidgetTester tester) async {
    final MockApp app = await MockApp.create('empty');
    await storeCustomDns(app.options);
    await storePublicHttpServers(app.options);
    app.preferences.customRingtoneLost = true;
    await launch(tester, app);

    await press(tester, 'Review Settings');

    expect(find.byType(NetworkSettingsSection), findsOneWidget);
    expect(await anyDnsKey(app.options), isFalse);
    expect(find.text('Custom Ringtone Removed'), findsNothing);

    await tester.tap(find.bySemanticsLabel('Close Settings'));
    await settle(tester);
    expect(find.byType(SettingsPage), findsNothing);
    expect(find.text('Custom Ringtone Removed'), findsOneWidget);
  });

  testWidgets(
      'the settings button opens the general section, and the page ends '
      'above the keyboard', (WidgetTester tester) async {
    setCanvasSize(tester, const Size(411, 915));
    final MockApp app = await MockApp.create('empty');
    await launch(tester, app);
    expect(find.text(_title), findsNothing);

    await tester.tap(find.bySemanticsLabel('Settings'));
    await settle(tester);
    expect(find.byType(GeneralSettings), findsOneWidget);
    expect(find.byType(NetworkSettingsSection), findsNothing);
    expect(tester.getRect(find.byType(SettingsPage)).bottom, 915);

    tester.view.viewInsets = const FakeViewPadding(bottom: 300);
    await settle(tester);
    expect(tester.getRect(find.byType(SettingsPage)).bottom, 615);
  }, variant: TargetPlatformVariant.only(TargetPlatform.android));

  for (final Size window in const <Size>[
    Size(915, 411),
    Size(640, 360),
    Size(411, 915),
  ]) {
    for (final double scale in const <double>[1.0, 2.0]) {
      testWidgets(
          'the notice and the form fit a phone of ${window.width.toInt()} by '
          '${window.height.toInt()} at text size $scale',
          (WidgetTester tester) async {
        setCanvasSize(tester, window);
        tester.view.padding = const FakeViewPadding(top: 24);
        tester.platformDispatcher.textScaleFactorTestValue = scale;
        addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
        final MockApp app = await MockApp.create('empty');
        await storeCustomDns(app.options);
        await storePublicHttpServers(app.options);
        await launch(tester, app);

        expect(find.textContaining('custom DNS server'), findsOneWidget);
        final Finder later = buttonOf(find.text('Later'));
        final Finder review = buttonOf(find.text('Review Settings'));
        await tester.ensureVisible(later);
        await tester.pump();
        expect(later.hitTestable(), findsOneWidget);
        await tester.ensureVisible(review);
        await tester.pump();
        expect(review.hitTestable(), findsOneWidget);
        await tester.tap(review);
        await settle(tester);

        expect(find.byType(NetworkSettingsSection), findsOneWidget);
        final Finder relays = textFieldLabelled('Relay URLs');
        final Finder pkarr = textFieldLabelled('Pkarr Relay');
        expect(find.textContaining('private IP address'), findsNWidgets(2));
        await tester.ensureVisible(pkarr);
        await tester.pump();
        expect(pkarr.hitTestable(), findsOneWidget);
        await tester.enterText(pkarr, 'https://pkarr.example.com');
        await tester.ensureVisible(relays);
        await tester.pump();
        await tester.enterText(relays, 'https://relay.example.com');
        await tester.pump();
        expect(find.textContaining('private IP address'), findsNothing);
        final Finder save = buttonOf(find.text('Save Changes'));
        await tester.ensureVisible(save);
        await tester.pump();
        expect(save.hitTestable(), findsOneWidget);
        expect(tester.getSize(find.text('Save Changes')).width,
            lessThanOrEqualTo(tester.getSize(save).width),
            reason: 'the label fits its button');
      }, variant: TargetPlatformVariant.only(TargetPlatform.android));
    }
  }
}
