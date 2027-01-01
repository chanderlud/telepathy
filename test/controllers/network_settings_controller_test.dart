import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' show Color;

import 'package:flutter/services.dart' show PlatformException;
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/network_settings_controller.dart';
import 'package:telepathy/core/constants/network_constants.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/models/overlay_config.dart';

import '../support/preferences/parked_preferences.dart';
import '../support/preferences/refusing_preferences.dart';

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

/// A store that fails to read [unreadable], as one that is busy does.
final class _UnreadablePreferences extends InMemorySharedPreferencesAsync {
  _UnreadablePreferences(this.unreadable) : super.empty();

  final String unreadable;

  Never _busy() => throw PlatformException(code: 'busy', message: unreadable);

  @override
  Future<bool?> getBool(String key, SharedPreferencesOptions options) async =>
      key == unreadable ? _busy() : super.getBool(key, options);

  @override
  Future<int?> getInt(String key, SharedPreferencesOptions options) async =>
      key == unreadable ? _busy() : super.getInt(key, options);

  @override
  Future<String?> getString(
          String key, SharedPreferencesOptions options) async =>
      key == unreadable ? _busy() : super.getString(key, options);

  @override
  Future<List<String>?> getStringList(
          String key, SharedPreferencesOptions options) async =>
      key == unreadable ? _busy() : super.getStringList(key, options);
}

class _ScreenshareConfig extends Fake implements ScreenshareConfig {
  @override
  Uint8List toBytes() => Uint8List.fromList(<int>[7, 60]);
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

  test('settings that cannot be stored never reach the backend', () async {
    final RefusingPreferences store = RefusingPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    controller = NetworkSettingsController(options: SharedPreferencesAsync());
    addTearDown(controller.dispose);
    const List<String> removable = <String>[
      'relays',
      'pkarrRelay',
    ];

    Future<void> expectUnused(
        NetworkSettings previous, NetworkSettings next, String key) async {
      store.refused.clear();
      controller.networkSettings = previous;
      await controller.applyNetworkSettings(previous, telepathy: backend);
      backend.applied.clear();
      store.refused.add(key);

      await expectLater(
          controller.applyNetworkSettings(next, telepathy: backend),
          throwsA(isA<PlatformException>()),
          reason: key);

      expect(backend.applied, isEmpty, reason: key);
      expectSettings(controller.networkSettings, previous);
    }

    for (final String key in <String>[
      'listenPort',
      'bindAddresses',
      'customRelaysEnabled',
      'customPkarrEnabled',
      ...removable,
    ]) {
      await expectUnused(defaults, _custom, key);
    }
    for (final String key in removable) {
      await expectUnused(_custom, defaults, key);
    }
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

    // The stored servers were replaced behind the controller's back.
    await options.setStringList('relays', [_relay]);
    await options.setString('pkarrRelay', _pkarr);
    controller.networkSettings = await controller.loadNetworkSettings();
    expect(controller.skippedServers, isFalse);
    expect(controller.savedNetworkSettings.relays, [_relay]);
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

  /// What version 2.11 stored for a user with a custom DNS server and servers
  /// of their own, some of which now need HTTPS.
  Future<void> storeAsVersion211() async {
    await options.setInt('listenPort', 40142);
    await options.setStringList('bindAddresses', <String>['0.0.0.0', '::']);
    await options.setBool('customRelaysEnabled', true);
    await options.setStringList('relays', <String>[
      'http://relay.example.com',
      'http://192.168.4.5:3340',
      _relay,
    ]);
    await options.setBool('customDnsEnabled', true);
    await options.setString('dnsEndpoint', '9.9.9.9:53');
    await options.setString('dnsOriginDomain', 'dns.iroh.example.');
    await options.setBool('customPkarrEnabled', true);
    await options.setString('pkarrRelay', 'http://pkarr.example.com');
  }

  test('a start uses the servers it can and leaves the stored ones alone',
      () async {
    await storeAsVersion211();

    controller.networkSettings = await controller.loadNetworkSettings();

    expect(controller.networkSettings.listenPort, 40142);
    expect(controller.networkSettings.relays,
        <String>['http://192.168.4.5:3340', _relay]);
    expect(controller.networkSettings.pkarrRelay, isNull);
    expect(controller.customDnsRemoved, isTrue);
    expect(controller.skippedServers, isTrue);
    expect(controller.savedNetworkSettings.relays, <String>[
      'http://relay.example.com',
      'http://192.168.4.5:3340',
      _relay
    ]);
    expect(
        controller.savedNetworkSettings.pkarrRelay, 'http://pkarr.example.com');
    expect(await options.getStringList('relays'), <String>[
      'http://relay.example.com',
      'http://192.168.4.5:3340',
      _relay
    ]);
    expect(await options.getString('pkarrRelay'), 'http://pkarr.example.com');
    expect(await options.getString('dnsEndpoint'), '9.9.9.9:53');
  });

  test('reading the DNS notice removes the old DNS settings and nothing else',
      () async {
    await storeAsVersion211();
    controller.networkSettings = await controller.loadNetworkSettings();
    final Set<String> before = await options.getKeys();

    await controller.acknowledgeDnsRemoval();

    expect(controller.customDnsRemoved, isFalse);
    expect(
        await options.getKeys(),
        before.difference(
            <String>{'customDnsEnabled', 'dnsEndpoint', 'dnsOriginDomain'}));
    expect(controller.skippedServers, isTrue,
        reason: 'the servers still wait for their review');

    await controller.loadNetworkSettings();
    expect(controller.customDnsRemoved, isFalse);
  });

  test('old DNS settings that cannot be removed are reported at the next start',
      () async {
    final RefusingPreferences store = RefusingPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    options = SharedPreferencesAsync();
    controller = NetworkSettingsController(options: options);
    addTearDown(controller.dispose);
    await storeAsVersion211();
    await controller.loadNetworkSettings();
    store.refused.add('dnsOriginDomain');

    await controller.acknowledgeDnsRemoval();

    expect(controller.customDnsRemoved, isTrue);
    final NetworkSettingsController restarted =
        NetworkSettingsController(options: options);
    addTearDown(restarted.dispose);
    await restarted.loadNetworkSettings();
    expect(restarted.customDnsRemoved, isTrue);

    store.refused.clear();
    await restarted.acknowledgeDnsRemoval();
    expect(restarted.customDnsRemoved, isFalse);
    expect(await options.containsKey('dnsEndpoint'), isFalse);
  });

  test('a stored server is used only when it is safe without HTTPS', () async {
    const List<String> usable = <String>[
      'https://relay.example.com',
      'HTTPS://RELAY-EU.EXAMPLE.COM',
      'http://localhost:3340',
      'http://127.0.0.1:3340',
      'http://[::1]:3340',
      'http://10.1.2.3',
      'http://172.16.0.9',
      'http://172.31.255.254',
      'http://192.168.1.20:8080',
      'http://[fd12:3456::1]',
    ];
    const List<String> skipped = <String>[
      'http://relay.example.com',
      'relay.example.com',
      '',
      'ftp://relay.example.com',
      'wss://relay.example.com',
      'https://',
      // Next to the private ranges.
      'http://172.32.0.1',
      'http://192.169.0.1',
      'http://11.0.0.1',
      'http://169.254.10.10',
      'http://100.64.0.1',
      'http://[fe80::1]',
      'http://[2001:db8::1]',
      // Names that only look local.
      'http://localhost.example.com',
      'http://127.0.0.1.example.com',
      'http://192.168.1.1.example.com',
      'http://example.com#@192.168.1.1',
      'https://\u202erelay.example.com',
    ];
    await options.setBool('customRelaysEnabled', true);
    await options.setStringList('relays', <String>[
      for (int i = 0; i < skipped.length; i++) ...<String>[
        skipped[i],
        if (i < usable.length) usable[i],
      ],
    ]);

    final NetworkSettings loaded = await controller.loadNetworkSettings();

    expect(loaded.relays, usable);
    expect(controller.skippedServers, isTrue);
    for (final String server in skipped) {
      await options.setBool('customPkarrEnabled', true);
      await options.setString('pkarrRelay', server);
      expect((await controller.loadNetworkSettings()).pkarrRelay, isNull,
          reason: server);
    }
    for (final String server in usable) {
      await options.setString('pkarrRelay', server);
      expect((await controller.loadNetworkSettings()).pkarrRelay, server);
    }
  });

  test('a store that does not answer ends the start', () async {
    for (final String key in <String>[
      'listenPort',
      'bindAddresses',
      'customRelaysEnabled',
      'relays',
      'customPkarrEnabled',
      'pkarrRelay',
      'customDnsEnabled',
    ]) {
      final _UnreadablePreferences store = _UnreadablePreferences(key);
      SharedPreferencesAsyncPlatform.instance = store;
      final SharedPreferencesAsync busy = SharedPreferencesAsync();
      await busy.setBool('customRelaysEnabled', true);
      await busy.setBool('customPkarrEnabled', true);
      final NetworkSettingsController starting =
          NetworkSettingsController(options: busy);
      addTearDown(starting.dispose);

      await expectLater(
          starting.loadNetworkSettings(), throwsA(isA<PlatformException>()),
          reason: key);
    }
  });

  test('a stored value of another type counts as not stored', () async {
    const NetworkSettings stored = NetworkSettings(
      listenPort: 40142,
      bindAddresses: <String>['127.0.0.1'],
      relays: <String>[_relay],
      pkarrRelay: _pkarr,
    );
    final Map<String, Object> good = <String, Object>{
      'listenPort': 40142,
      'bindAddresses': <String>['127.0.0.1'],
      'customRelaysEnabled': true,
      'relays': <String>[_relay],
      'customPkarrEnabled': true,
      'pkarrRelay': _pkarr,
      'customDnsEnabled': true,
    };
    final Map<String, (Object, NetworkSettings)> damaged =
        <String, (Object, NetworkSettings)>{
      'listenPort': (
        '40142',
        const NetworkSettings(
            listenPort: defaultListenPort,
            bindAddresses: <String>['127.0.0.1'],
            relays: <String>[_relay],
            pkarrRelay: _pkarr)
      ),
      'bindAddresses': (
        '127.0.0.1',
        const NetworkSettings(
            listenPort: 40142,
            bindAddresses: defaultBindAddresses,
            relays: <String>[_relay],
            pkarrRelay: _pkarr)
      ),
      'customRelaysEnabled': (
        'true',
        const NetworkSettings(
            listenPort: 40142,
            bindAddresses: <String>['127.0.0.1'],
            pkarrRelay: _pkarr)
      ),
      'relays': (
        _relay,
        const NetworkSettings(
            listenPort: 40142,
            bindAddresses: <String>['127.0.0.1'],
            pkarrRelay: _pkarr)
      ),
      'customPkarrEnabled': (
        1,
        const NetworkSettings(
            listenPort: 40142,
            bindAddresses: <String>['127.0.0.1'],
            relays: <String>[_relay])
      ),
      'pkarrRelay': (
        7,
        const NetworkSettings(
            listenPort: 40142,
            bindAddresses: <String>['127.0.0.1'],
            relays: <String>[_relay])
      ),
      'customDnsEnabled': ('yes', stored),
    };

    for (final MapEntry<String, (Object, NetworkSettings)> entry
        in damaged.entries) {
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.withData(
              <String, Object>{...good, entry.key: entry.value.$1});
      final NetworkSettingsController restarted =
          NetworkSettingsController(options: SharedPreferencesAsync());
      addTearDown(restarted.dispose);

      expectSettings(await restarted.loadNetworkSettings(), entry.value.$2);
      expect(restarted.skippedServers, isFalse, reason: entry.key);
      expect(restarted.customDnsRemoved, entry.key != 'customDnsEnabled',
          reason: entry.key);
    }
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

  test('codec values outside their range are brought to its nearest end',
      () async {
    controller.codecConfig = await controller.loadCodecConfig();
    int notifications = 0;
    controller.addListener(() => notifications++);

    await controller.updateCodec(residualBits: 1.2, vbrEffort: -3);
    expect(controller.codecConfig.residualBits, 2);
    expect(controller.codecConfig.vbrEffort, 0);
    await controller.updateCodec(residualBits: 2.04);
    expect(controller.codecConfig.residualBits, 2);
    await controller.updateCodec(residualBits: 8.6);
    expect(controller.codecConfig.residualBits, 8);
    await controller.updateCodec(residualBits: 7.96);
    expect(controller.codecConfig.residualBits, 8);
    expect(notifications, 4, reason: 'every change is announced');

    await controller.updateCodec(enabled: false);
    expect(controller.codecConfig.enabled, isFalse);
    expect((await controller.loadCodecConfig()).enabled, isFalse);
    expect((await controller.loadCodecConfig()).residualBits, 8);

    // A stored effort from a version with more levels.
    await options.setInt('codecVbrEffort', 99);
    expect((await controller.loadCodecConfig()).vbrEffort, 6);
  });

  test('stored bits that no peer accepts become the ones the core would use',
      () async {
    for (final (double stored, double used) in <(double, double)>[
      (double.nan, 2),
      (double.negativeInfinity, 2),
      (0, 2),
      (1.9, 2),
      (6.5, 6.5),
      (8.1, 8),
      (double.infinity, 8),
    ]) {
      await options.setDouble('codecResidualBits', stored);
      expect((await controller.loadCodecConfig()).residualBits, used,
          reason: '$stored');
    }
  });

  test('stored overlay numbers that cannot be drawn become the default ones',
      () async {
    for (final double broken in <double>[double.nan, double.infinity]) {
      await options.setDouble('overlayX', broken);
      await options.setDouble('overlayY', broken);
      await options.setDouble('overlayWidth', broken);
      await options.setDouble('overlayHeight', broken);
      final OverlayConfig loaded = await controller.loadOverlayConfig();
      expect(
          (loaded.x, loaded.y, loaded.width, loaded.height), (0, 0, 600, 38));
    }

    // Another screen can lie left of or above the main one, but a window needs
    // at least a pixel each way.
    await options.setDouble('overlayX', -1920);
    await options.setDouble('overlayY', -40);
    for (final (double stored, (double, double) used)
        in <(double, (double, double))>[
      (-20, (600, 38)),
      (0, (600, 38)),
      (0.4, (600, 38)),
      (1, (1, 1)),
    ]) {
      await options.setDouble('overlayWidth', stored);
      await options.setDouble('overlayHeight', stored);
      final OverlayConfig loaded = await controller.loadOverlayConfig();
      expect((loaded.width, loaded.height), used, reason: '$stored');
      expect((loaded.x, loaded.y), (-1920, -40));
    }

    for (final (int stored, int used) in <(int, int)>[
      (-4, 0),
      (36, 36),
      (900, 70),
    ]) {
      await options.setInt('overlayFontHeight', stored);
      expect((await controller.loadOverlayConfig()).fontHeight, used);
    }
  });

  test('the overlay starts as the default one, and a saved one comes back',
      () async {
    final OverlayConfig fresh = await controller.loadOverlayConfig();
    expect(fresh.enabled, isFalse);
    expect((fresh.x, fresh.y, fresh.width, fresh.height), (0, 0, 600, 38));
    expect(fresh.fontFamily, 'Inconsolata');
    expect(fresh.fontHeight, 36);
    expect(fresh.fontColor, const Color(0xFFFFFFFF));
    expect(fresh.backgroundColor, const Color(0x80000000));

    controller.overlayConfig = OverlayConfig(
      enabled: true,
      x: 120.5,
      y: 48,
      width: 640,
      height: 44,
      fontFamily: 'JetBrains Mono',
      fontColor: const Color(0xFFE5E7EB),
      fontHeight: 28,
      backgroundColor: const Color(0xCC1E1B4B),
    );
    await controller.saveOverlayConfig();

    final OverlayConfig saved = await controller.loadOverlayConfig();
    expect(saved.enabled, isTrue);
    expect((saved.x, saved.y, saved.width, saved.height), (120.5, 48, 640, 44));
    expect(saved.fontFamily, 'JetBrains Mono');
    expect(saved.fontHeight, 28);
    expect(saved.fontColor, const Color(0xFFE5E7EB));
    expect(saved.backgroundColor, const Color(0xCC1E1B4B));
  });

  test('codec and overlay changes are saved one at a time', () async {
    final ParkedPreferences store = ParkedPreferences();
    SharedPreferencesAsyncPlatform.instance = store;
    controller = NetworkSettingsController(options: SharedPreferencesAsync());
    addTearDown(controller.dispose);
    controller.codecConfig = await controller.loadCodecConfig();
    controller.overlayConfig = await controller.loadOverlayConfig();
    store.parking = true;

    final Future<void> first = controller.updateCodec(residualBits: 3);
    final Future<void> second = controller.updateCodec(residualBits: 7);
    controller.overlayConfig.fontHeight = 28;
    final Future<void> overlay = controller.saveOverlayConfig();
    final Future<void> last = controller.updateCodec(enabled: false);
    await pumpEventQueue();
    expect(controller.codecConfig.residualBits, 7);
    expect(store.waiting, <String>['codecEnabled'],
        reason: 'the second change has not reached the store yet');

    // Let every write through as it comes up.
    final List<String> order = <String>[];
    while (store.waiting.isNotEmpty) {
      order.add(store.waiting.single);
      store.finish(store.waiting.single);
      await pumpEventQueue();
    }
    await Future.wait(<Future<void>>[first, second, overlay, last]);

    expect(
        order.where((String key) => key == 'codecResidualBits'), hasLength(3));
    expect(order.last, 'codecVbrEffort');
    store.parking = false;
    expect((await controller.loadCodecConfig()).residualBits, 7);
    expect((await controller.loadOverlayConfig()).fontHeight, 28);
  });

  test('codec, overlay and screenshare settings outlive a failed save',
      () async {
    SharedPreferencesAsyncPlatform.instance = RefusingPreferences()
      ..refused
          .addAll(<String>['codecVbr', 'overlayX', 'screenshareConfigBuffer']);
    controller = NetworkSettingsController(options: SharedPreferencesAsync());
    addTearDown(controller.dispose);
    final ScreenshareConfig screenshare = _ScreenshareConfig();
    controller
      ..codecConfig = await controller.loadCodecConfig()
      ..overlayConfig = await controller.loadOverlayConfig()
      ..screenshareConfig = screenshare;
    console.logs.clear();

    await controller.updateCodec(vbr: false);
    controller.overlayConfig.x = 40;
    await controller.saveOverlayConfig();
    await controller.saveScreenshareConfig();

    expect(controller.codecConfig.vbr, isFalse);
    expect(controller.overlayConfig.x, 40);
    expect(controller.screenshareConfig, same(screenshare));
    expect(
        console.logs.map((Log log) => (log.type, log.message)),
        everyElement(isA<(String, String)>()
            .having((entry) => entry.$1, 'type', 'error')
            .having((entry) => entry.$2, 'message', contains('no-space'))));
    expect(console.logs, hasLength(3));
  });

  test('a second save of the network settings waits for the first', () async {
    controller.networkSettings = defaults;
    final _SlowBackend slow = _SlowBackend();
    const NetworkSettings later = NetworkSettings(
      listenPort: 40999,
      bindAddresses: <String>['127.0.0.1'],
    );

    final Future<AppliedNetworkSettings> first =
        controller.applyNetworkSettings(_custom, telepathy: slow);
    final Future<AppliedNetworkSettings> second =
        controller.applyNetworkSettings(later, telepathy: slow);
    while (slow.waiting.isEmpty) {
      await pumpEventQueue();
    }
    await pumpEventQueue();
    expect(slow.waiting, hasLength(1),
        reason: 'the second save has not reached the backend');
    expectSettings(await controller.loadNetworkSettings(), _custom);

    // The first save is refused after the second was asked for.
    slow.waiting.removeAt(0).completeError(const NetworkSettingsError(
        field: NetworkSettingsField.relays, message: 'no such relay'));
    await expectLater(first, throwsA(isA<NetworkSettingsError>()));
    while (slow.waiting.isEmpty) {
      await pumpEventQueue();
    }
    slow.waiting.removeAt(0).complete();
    await second;

    expectSettings(controller.networkSettings, later);
    expectSettings(await controller.loadNetworkSettings(), later);
  });
}

/// A backend that takes settings over only when the test lets it.
class _SlowBackend extends Fake implements Telepathy {
  final List<Completer<void>> waiting = <Completer<void>>[];

  @override
  Future<AppliedNetworkSettings> applyNetworkSettings(
      {required NetworkSettings settings}) async {
    final Completer<void> taken = Completer<void>();
    waiting.add(taken);
    await taken.future;
    return AppliedNetworkSettings(settings: settings);
  }
}
