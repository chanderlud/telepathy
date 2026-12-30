import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/network_settings_controller.dart';
import 'package:telepathy/core/constants/network_constants.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/rust/types.dart';

import '../support/native_rust_lib.dart';

const String _relay = 'https://relay-us.iroh.example/';
const String _pkarr = 'https://pkarr.iroh.example/';

const NetworkSettings _custom = NetworkSettings(
  listenPort: 40142,
  bindAddresses: <String>['127.0.0.1', '::1'],
  relays: <String>[_relay, 'https://relay-eu.iroh.example/'],
  pkarrRelay: _pkarr,
);

/// Takes settings over as the core does, or refuses them.
class _Backend extends Fake implements Telepathy {
  NetworkSettingsError? refusal;
  String? connectionError;
  final List<NetworkSettings> applied = <NetworkSettings>[];

  @override
  Future<AppliedNetworkSettings> applyNetworkSettings(
      {required NetworkSettings settings}) async {
    if (refusal case final NetworkSettingsError error) throw error;
    applied.add(settings);
    return AppliedNetworkSettings(
        settings: settings, connectionError: connectionError);
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(initNativeRustLib);
  tearDownAll(RustLib.dispose);

  late SharedPreferencesAsync options;
  late NetworkSettingsController controller;
  late _Backend backend;

  setUp(() {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
    options = SharedPreferencesAsync();
    controller = NetworkSettingsController(options: options);
    addTearDown(controller.dispose);
    backend = _Backend();
  });

  void expectSettings(NetworkSettings actual, NetworkSettings expected) {
    expect(actual.listenPort, expected.listenPort);
    expect(actual.bindAddresses, expected.bindAddresses);
    expect(actual.relays, expected.relays);
    expect(actual.pkarrRelay, expected.pkarrRelay);
  }

  const NetworkSettings defaults = NetworkSettings(
    listenPort: defaultListenPort,
    bindAddresses: defaultBindAddresses,
  );

  test('nothing stored means the defaults', () async {
    expectSettings(await controller.loadNetworkSettings(), defaults);
  });

  test('applied settings are in use, and are there after a restart', () async {
    controller.networkSettings = defaults;

    await controller.applyNetworkSettings(_custom, telepathy: backend);

    expect(backend.applied, hasLength(1));
    expectSettings(controller.networkSettings, _custom);
    expectSettings(await controller.loadNetworkSettings(), _custom);
  });

  test('going back to the defaults forgets the custom values', () async {
    controller.networkSettings = defaults;
    await controller.applyNetworkSettings(_custom, telepathy: backend);

    await controller.applyNetworkSettings(defaults, telepathy: backend);

    expectSettings(await controller.loadNetworkSettings(), defaults);
    for (final String key in <String>[
      'relays',
      'pkarrRelay',
    ]) {
      expect(await options.containsKey(key), isFalse, reason: key);
    }
  });

  test('refused settings leave the previous ones in use and stored', () async {
    controller.networkSettings = defaults;
    await controller.applyNetworkSettings(_custom, telepathy: backend);
    backend.refusal =
        const NetworkSettingsError(message: 'Cannot restart during a call');

    await expectLater(
      controller.applyNetworkSettings(defaults, telepathy: backend),
      throwsA(isA<NetworkSettingsError>()),
    );

    expectSettings(controller.networkSettings, _custom);
    expectSettings(await controller.loadNetworkSettings(), _custom);
  });

  test('settings that cannot connect yet are kept', () async {
    controller.networkSettings = defaults;
    backend.connectionError = 'relay unreachable';

    final AppliedNetworkSettings applied =
        await controller.applyNetworkSettings(_custom, telepathy: backend);

    expect(applied.connectionError, 'relay unreachable');
    expectSettings(await controller.loadNetworkSettings(), _custom);
  });

  test('a custom section stored without its values is left out', () async {
    await options.setBool('customRelaysEnabled', true);
    await options.setStringList('relays', <String>[]);
    await options.setBool('customPkarrEnabled', true);
    await options.setStringList('bindAddresses', <String>[]);

    expectSettings(await controller.loadNetworkSettings(), defaults);
  });

  test('stored values of a section that is off are not used', () async {
    await options.setStringList('relays', <String>[_relay]);
    await options.setString('pkarrRelay', _pkarr);

    expectSettings(await controller.loadNetworkSettings(), defaults);
  });

  test('only enabled sections with skipped addresses need review', () async {
    await options.setStringList('relays', ['http://relay.example.com']);
    await options.setString('pkarrRelay', 'http://pkarr.example.com');
    await options.setBool('customDnsEnabled', false);
    await options.setString('dnsEndpoint', '1.1.1.1:53');
    expectSettings(await controller.loadNetworkSettings(), defaults);
    expect(controller.skippedServers, isFalse);
    expect(controller.customDnsRemoved, isFalse);

    await options.setBool('customRelaysEnabled', true);
    await options.setBool('customPkarrEnabled', true);
    expectSettings(await controller.loadNetworkSettings(), defaults);
    expect(controller.skippedServers, isTrue);
  });

  test('a refused fix keeps the skipped addresses for editing after restart',
      () async {
    const saved = ['http://relay.example.com', _relay];
    const pkarr = 'http://pkarr.example.com';
    await options.setBool('customRelaysEnabled', true);
    await options.setStringList('relays', saved);
    await options.setBool('customPkarrEnabled', true);
    await options.setString('pkarrRelay', pkarr);

    controller.networkSettings = await controller.loadNetworkSettings();
    expect(controller.networkSettings.relays, [_relay]);
    expect(controller.networkSettings.pkarrRelay, isNull);
    backend.refusal =
        const NetworkSettingsError(message: 'Cannot restart during a call');
    await expectLater(
      controller.applyNetworkSettings(_custom, telepathy: backend),
      throwsA(isA<NetworkSettingsError>()),
    );
    expect(controller.savedNetworkSettings.relays, saved);
    expect(controller.savedNetworkSettings.pkarrRelay, pkarr);
    expect(controller.networkSettings.relays, [_relay]);

    final restarted = NetworkSettingsController(options: options);
    addTearDown(restarted.dispose);
    restarted.networkSettings = await restarted.loadNetworkSettings();
    expect(restarted.savedNetworkSettings.relays, saved);
    expect(restarted.savedNetworkSettings.pkarrRelay, pkarr);
    expect(restarted.skippedServers, isTrue);

    backend.refusal = null;
    await restarted.applyNetworkSettings(_custom, telepathy: backend);
    expect(restarted.skippedServers, isFalse);
    expectSettings(restarted.savedNetworkSettings, _custom);
    expectSettings(await restarted.loadNetworkSettings(), _custom);
    expect(restarted.skippedServers, isFalse);
  });

  test('codec changes are limited, stored and loaded again', () async {
    controller.codecConfig = await controller.loadCodecConfig();
    expect(
        controller.codecConfig,
        const CodecConfig(
            enabled: true, vbr: true, residualBits: 5, vbrEffort: 0));

    await controller.updateCodec(vbr: false, residualBits: 6.54321);
    await controller.updateCodec(vbrEffort: 99);

    const CodecConfig expected =
        CodecConfig(enabled: true, vbr: false, residualBits: 6.5, vbrEffort: 6);
    expect(controller.codecConfig, expected);
    expect(await controller.loadCodecConfig(), expected);
  });
}
