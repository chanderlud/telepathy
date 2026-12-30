import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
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
