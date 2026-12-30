import 'dart:convert';

import 'package:flutter/services.dart' show PlatformException;
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/constants/overlay_constants.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';

import '../support/native_rust_lib.dart';

/// Stored settings that an earlier version or another program left unreadable.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(initNativeRustLib);
  tearDownAll(RustLib.dispose);
  tearDown(() => SharedPreferencesAsyncPlatform.instance = null);

  test('unreadable stored bind addresses restore the defaults', () async {
    final NetworkSettings fresh = await _settingsInUse(<String, Object>{});
    final NetworkSettings recovered = await _settingsInUse({
      'listenPort': 40142,
      'bindAddresses': <String>['0.0.0.0', 'localhost'],
    });

    expect(recovered.listenPort, fresh.listenPort);
    expect(recovered.bindAddresses, fresh.bindAddresses);
    expect(recovered.bindAddresses, contains('::'));
    expect(recovered.relays, isNull);
    expect(recovered.pkarrRelay, isNull);
  });

  test('startup keeps working settings when old servers cannot be used',
      () async {
    final NetworkSettings recovered = await _settingsInUse({
      'listenPort': 40142,
      'customRelaysEnabled': true,
      'relays': <String>[
        'relay.example.com',
        'http://relay.example.com',
        'http://127.0.0.1:3340',
      ],
      'customDnsEnabled': true,
      'dnsEndpoint': 'dns.example.com:53',
      'dnsOriginDomain': 'dns.example.com.',
      'customPkarrEnabled': true,
      'pkarrRelay': 'http://pkarr.example.com',
    });
    expect(recovered.listenPort, 40142);
    expect(recovered.relays, ['http://127.0.0.1:3340/']);
    expect(recovered.pkarrRelay, isNull);
  });

  test('stored network values of another type start the app with the defaults',
      () async {
    final NetworkSettings fresh = await _settingsInUse(<String, Object>{});
    final NetworkSettings recovered = await _settingsInUse(<String, Object>{
      'listenPort': '40142',
      'bindAddresses': '0.0.0.0',
      'customRelaysEnabled': 'true',
      'relays': 'https://relay.example.com',
      'customDnsEnabled': 'yes',
      'customPkarrEnabled': 1,
      'pkarrRelay': 7,
    });

    expect(recovered.listenPort, fresh.listenPort);
    expect(recovered.bindAddresses, fresh.bindAddresses);
    expect(recovered.relays, isNull);
    expect(recovered.pkarrRelay, isNull);
  });

  test('an unreadable stored screenshare configuration starts as a new one',
      () async {
    final List<String> unreadable = <String>[
      'not base64 at all %%',
      // Cut off in the middle of a write.
      'AAECAwQFBg',
      // Base64, but of nothing the core wrote.
      base64Encode(<int>[0xff, 0x00, 0x7f]),
    ];
    for (final String stored in unreadable) {
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.withData(
              <String, Object>{'screenshareConfigBuffer': stored});
      final NetworkSettingsController controller =
          NetworkSettingsController(options: SharedPreferencesAsync());

      final ScreenshareConfig config = await controller.loadScreenshareConfig();

      expect(await config.recordingConfig(), isNull, reason: stored);
    }
  });

  test('a stored screenshare configuration is used again', () async {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.withData(<String, Object>{
      'screenshareConfigBuffer': base64Encode(<int>[
        1, // recording options were stored
        5, 0, 0, 0, // libx265
        4, 0, 0, 0, // X11 Grab
        0x00, 0x09, 0x3d, 0x00, // 4,000,000 bits per second
        60, 0, 0, 0, // frames per second
        1, 0x38, 0x04, 0, 0, // 1080 lines
        0x80, 0x07, 0, 0, 0x38, 0x04, 0, 0, // a viewer of 1920 by 1080
      ]),
    });
    final NetworkSettingsController controller =
        NetworkSettingsController(options: SharedPreferencesAsync());
    addTearDown(controller.dispose);
    await controller.init();

    final RecordingConfig? options = await controller.recordingConfig();

    expect(options?.encoder(), 'libx265');
    expect(options?.device(), 'X11 Grab');
    expect(options?.bitrate(), 4000000);
    expect(options?.framerate(), 60);
    expect(options?.height(), 1080);
  });

  test('a start loads every stored setting before it is announced', () async {
    final InMemorySharedPreferencesAsync store =
        InMemorySharedPreferencesAsync.withData(<String, Object>{
      'listenPort': 40142,
      'codecEnabled': false,
      'overlayFontHeight': 24,
    });
    SharedPreferencesAsyncPlatform.instance = store;
    final NetworkSettingsController controller =
        NetworkSettingsController(options: SharedPreferencesAsync());
    addTearDown(controller.dispose);
    final List<(int, bool, int)> announced = <(int, bool, int)>[];
    controller.addListener(() => announced.add((
          controller.networkSettings.listenPort,
          controller.codecConfig.enabled,
          controller.overlayConfig.fontHeight,
        )));

    await controller.init();

    expect(announced, <(int, bool, int)>[(40142, false, 24)]);
    expect(await controller.screenshareConfig.recordingConfig(), isNull);
  });

  test('an unreadable stored overlay starts the app with the default one',
      () async {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.withData(
            <String, Object>{'overlayX': 'left', 'overlayFontHeight': 24});
    final NetworkSettingsController controller =
        NetworkSettingsController(options: SharedPreferencesAsync());
    addTearDown(controller.dispose);

    await controller.init();

    expect(controller.overlayConfig.x, defaultOverlayX);
    expect(controller.overlayConfig.fontHeight, defaultOverlayFontHeight);
  });

  test('an overlay the store cannot read right now is not taken for damaged',
      () async {
    final _BusyPreferences store = _BusyPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    final NetworkSettingsController controller =
        NetworkSettingsController(options: SharedPreferencesAsync());
    addTearDown(controller.dispose);
    await SharedPreferencesAsync().setDouble('overlayX', 44);
    store.busy = true;

    await expectLater(
        controller.loadOverlayConfig(), throwsA(isA<PlatformException>()));

    store.busy = false;
    expect((await controller.loadOverlayConfig()).x, 44);
  });
}

/// Preferences whose file another process holds while [busy].
final class _BusyPreferences extends InMemorySharedPreferencesAsync {
  _BusyPreferences() : super.empty();

  bool busy = false;

  @override
  Future<double?> getDouble(
      String key, SharedPreferencesOptions options) async {
    if (busy) throw PlatformException(code: 'busy');
    return super.getDouble(key, options);
  }
}

/// Loads [stored] as the app does, and returns what the core uses.
Future<NetworkSettings> _settingsInUse(Map<String, Object> stored) async {
  SharedPreferencesAsyncPlatform.instance =
      InMemorySharedPreferencesAsync.withData(stored);
  final NetworkSettingsController controller =
      NetworkSettingsController(options: SharedPreferencesAsync());
  final Telepathy telepathy = Telepathy(
    host: SoundPlayer(outputVolume: 0).host(),
    networkSettings: await controller.loadNetworkSettings(),
    screenshareConfig: await ScreenshareConfig.default_(),
    overlay: await Overlay.default_(),
    codecConfig: await controller.loadCodecConfig(),
    onEvent: (CoreEvent _) async {},
  );
  final NetworkSettings settings = telepathy.networkSettings();
  await telepathy.shutdown();
  return settings;
}
