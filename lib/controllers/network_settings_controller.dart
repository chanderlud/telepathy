import 'dart:async';
import 'dart:convert';
import 'dart:ui';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/constants/audio_constants.dart';
import 'package:telepathy/core/constants/network_constants.dart';
import 'package:telepathy/core/constants/overlay_constants.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/turn_queue.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';

class NetworkSettingsController with ChangeNotifier {
  final SharedPreferencesAsync options;

  /// The network settings in use. Before the backend starts, these are the stored
  /// ones.
  late NetworkSettings networkSettings;

  late ScreenshareConfig screenshareConfig;

  late OverlayConfig overlayConfig;

  late CodecConfig codecConfig;

  NetworkSettingsController({required this.options});

  Future<void> init() async {
    networkSettings = await loadNetworkSettings();
    screenshareConfig = await loadScreenshareConfig();
    overlayConfig = await loadOverlayConfig();
    codecConfig = await loadCodecConfig();
    notifyListeners();
  }

  /// Reads the stored settings. A custom section that is switched on but stored
  /// without its values is left out, which means the defaults.
  Future<NetworkSettings> loadNetworkSettings() async {
    final List<String>? bindAddresses =
        await options.getStringList('bindAddresses');
    final List<String>? relays = await options.getStringList('relays');
    final String? endpoint = await options.getString('dnsEndpoint');
    final String? originDomain = await options.getString('dnsOriginDomain');
    final bool customRelays =
        await options.getBool('customRelaysEnabled') ?? false;
    final bool customDns = await options.getBool('customDnsEnabled') ?? false;
    final bool customPkarr =
        await options.getBool('customPkarrEnabled') ?? false;

    return NetworkSettings(
      listenPort: await options.getInt('listenPort') ?? defaultListenPort,
      bindAddresses: bindAddresses == null || bindAddresses.isEmpty
          ? defaultBindAddresses
          : bindAddresses,
      relays:
          customRelays && relays != null && relays.isNotEmpty ? relays : null,
      dns: customDns &&
              endpoint != null &&
              endpoint.isNotEmpty &&
              originDomain != null &&
              originDomain.isNotEmpty
          ? DnsSettings(endpoint: endpoint, originDomain: originDomain)
          : null,
      pkarrRelay: customPkarr ? await options.getString('pkarrRelay') : null,
    );
  }

  /// Stores [settings] and hands them to the backend. Settings it cannot
  /// connect with yet are kept, and the result says why. An error restores the
  /// previous settings.
  Future<AppliedNetworkSettings> applyNetworkSettings(
    NetworkSettings settings, {
    required Telepathy telepathy,
  }) {
    final Future<AppliedNetworkSettings> change = _networkChanges
        .add(() => _applyNetworkSettings(settings, telepathy: telepathy));
    final Future<void> end = change.then<void>((_) {}, onError: (Object _) {});
    _networkChange = end;
    unawaited(end.then((_) {
      if (identical(_networkChange, end)) _networkChange = null;
    }));
    return change;
  }

  /// Completes when the last change of [networkSettings] was taken or refused.
  /// Null while none is under way.
  Future<void>? get networkChange => _networkChange;
  Future<void>? _networkChange;

  /// A change stores its settings, hands them over and restores the previous
  /// ones when it is refused. A second one in between would be stored and then
  /// undone by the refusal of the first.
  final TurnQueue _networkChanges = TurnQueue();

  /// The writes of the codec, overlay and screenshare settings, which a store
  /// may finish in either order when two run at once.
  final TurnQueue _writes = TurnQueue();

  /// Completes once every change made so far was written.
  Future<void> settled() async {
    await _networkChanges.settled;
    // A change of the recording options ends by adding a write.
    await _recordingChanges.settled;
    await _writes.settled;
  }

  /// Hands every change that waits for its turn to the store at once.
  void saveNow() => _writes.startWaiting();

  /// These settings apply from the moment they are chosen. One that cannot be
  /// saved is in use until the app quits, and the failure is only logged. Each
  /// of the [writes] has a turn of its own, so that it may start early.
  Future<void> _save(String what, List<Future<void> Function()> writes) =>
      Future.wait(<Future<void>>[
        for (final Future<void> Function() write in writes)
          _writes.add(() async {
            try {
              await write();
            } catch (error) {
              DebugConsole.error('Failed to save the $what settings: $error');
            }
          }, mayStartEarly: true),
      ]);

  Future<AppliedNetworkSettings> _applyNetworkSettings(
    NetworkSettings settings, {
    required Telepathy telepathy,
  }) async {
    try {
      await _storeNetworkSettings(settings);
      final AppliedNetworkSettings applied =
          await telepathy.applyNetworkSettings(settings: settings);
      networkSettings = applied.settings;
      return applied;
    } catch (_) {
      try {
        await _storeNetworkSettings(networkSettings);
      } catch (error) {
        DebugConsole.error('failed to restore the network settings: $error');
      }
      rethrow;
    }
  }

  Future<void> _storeNetworkSettings(NetworkSettings settings) async {
    final NetworkSettings(:relays, :dns, :pkarrRelay) = settings;
    await options.setInt('listenPort', settings.listenPort);
    await options.setStringList('bindAddresses', settings.bindAddresses);

    await options.setBool('customRelaysEnabled', relays != null);
    if (relays != null) {
      await options.setStringList('relays', relays);
    } else {
      await options.remove('relays');
    }

    await options.setBool('customDnsEnabled', dns != null);
    if (dns != null) {
      await options.setString('dnsEndpoint', dns.endpoint);
      await options.setString('dnsOriginDomain', dns.originDomain);
    } else {
      await options.remove('dnsEndpoint');
      await options.remove('dnsOriginDomain');
    }

    await options.setBool('customPkarrEnabled', pkarrRelay != null);
    if (pkarrRelay != null) {
      await options.setString('pkarrRelay', pkarrRelay);
    } else {
      await options.remove('pkarrRelay');
    }
  }

  Future<ScreenshareConfig> loadScreenshareConfig() async {
    final String? stored = await options.getString('screenshareConfigBuffer');
    List<int> buffer = <int>[];
    if (stored != null) {
      try {
        buffer = base64Decode(stored);
      } on FormatException catch (error) {
        DebugConsole.warn(
            'ignoring the stored screenshare configuration: $error');
      }
    }
    return ScreenshareConfig.newInstance(buffer: buffer);
  }

  /// Checking recording options takes a while. A read waits for the changes
  /// before it, so that no form starts from options that are being replaced.
  final TurnQueue _recordingChanges = TurnQueue();

  /// The recording options in use, or null for the defaults.
  Future<RecordingConfig?> recordingConfig() =>
      _recordingChanges.add(() => screenshareConfig.recordingConfig());

  /// Has the backend check the options, and stores them when it takes them.
  /// Throws a [DartError] when it does not.
  Future<void> updateRecordingConfig(TemporaryConfig options) =>
      _recordingChanges.add(() async {
        await screenshareConfig.updateRecordingConfig(
            encoder: options.encoder,
            device: options.device,
            bitrate: options.bitrate,
            framerate: options.framerate,
            height: options.height);
        unawaited(saveScreenshareConfig());
      });

  Future<void> saveScreenshareConfig() =>
      _save('screenshare', <Future<void> Function()>[
        () => options.setString('screenshareConfigBuffer',
            base64Encode(screenshareConfig.toBytes())),
      ]);

  Future<CodecConfig> loadCodecConfig() async {
    final int vbrEffort = await options.getInt('codecVbrEffort') ?? 0;
    return CodecConfig(
      enabled: await options.getBool('codecEnabled') ?? true,
      vbr: await options.getBool('codecVbr') ?? true,
      // The core takes a value that is not a number for the lowest one.
      residualBits: withinLimits(
          await options.getDouble('codecResidualBits') ?? 5.0,
          minResidualBits,
          maxResidualBits,
          ifNaN: minResidualBits),
      vbrEffort: vbrEffort.clamp(0, maxVbrEffort),
    );
  }

  /// The caller must also hand the new [codecConfig] to the backend.
  Future<void> updateCodec({
    bool? enabled,
    bool? vbr,
    double? residualBits,
    int? vbrEffort,
  }) async {
    final double bits = (residualBits ?? codecConfig.residualBits)
        .clamp(minResidualBits, maxResidualBits);
    final CodecConfig updated = codecConfig = CodecConfig(
      enabled: enabled ?? codecConfig.enabled,
      vbr: vbr ?? codecConfig.vbr,
      residualBits: (bits * 10).round() / 10,
      vbrEffort: (vbrEffort ?? codecConfig.vbrEffort).clamp(0, maxVbrEffort),
    );
    notifyListeners();
    await _save('codec', <Future<void> Function()>[
      () => options.setBool('codecEnabled', updated.enabled),
      () => options.setBool('codecVbr', updated.vbr),
      () => options.setDouble('codecResidualBits', updated.residualBits),
      () => options.setInt('codecVbrEffort', updated.vbrEffort),
    ]);
  }

  /// The startup rounds these numbers, which fails for one that is not finite.
  Future<double> _finite(String key, double fallback) async {
    final double stored = await options.getDouble(key) ?? fallback;
    return stored.isFinite ? stored : fallback;
  }

  /// A window needs at least one pixel each way to be drawn.
  Future<double> _overlaySize(String key, double fallback) async {
    final double stored = await _finite(key, fallback);
    return stored < 1 ? fallback : stored;
  }

  Future<OverlayConfig> loadOverlayConfig() async {
    try {
      return OverlayConfig(
        enabled:
            await options.getBool('overlayEnabled') ?? defaultOverlayEnabled,
        x: await _finite('overlayX', defaultOverlayX),
        y: await _finite('overlayY', defaultOverlayY),
        width: await _overlaySize('overlayWidth', defaultOverlayWidth),
        height: await _overlaySize('overlayHeight', defaultOverlayHeight),
        fontFamily: await options.getString('overlayFontFamily') ??
            defaultOverlayFontFamily,
        fontColor: Color(await options.getInt('overlayFontColor') ??
            defaultOverlayFontColor),
        fontHeight: (await options.getInt('overlayFontHeight') ??
                defaultOverlayFontHeight)
            .clamp(0, maxOverlayFontHeight),
        backgroundColor: Color(await options.getInt('overlayBackgroundColor') ??
            defaultOverlayFontBackgroundColor),
      );
    } on TypeError catch (error) {
      // Only a stored value of another type is damaged. After a failed read,
      // the next save would replace a good overlay by the default one.
      DebugConsole.warn('invalid overlay config format: $error');

      return OverlayConfig(
        enabled: defaultOverlayEnabled,
        x: defaultOverlayX,
        y: defaultOverlayY,
        width: defaultOverlayWidth,
        height: defaultOverlayHeight,
        fontFamily: defaultOverlayFontFamily,
        fontColor: const Color(defaultOverlayFontColor),
        fontHeight: defaultOverlayFontHeight,
        backgroundColor: const Color(defaultOverlayFontBackgroundColor),
      );
    }
  }

  Future<void> saveOverlayConfig() =>
      _save('overlay', <Future<void> Function()>[
        () => options.setBool('overlayEnabled', overlayConfig.enabled),
        () => options.setDouble('overlayX', overlayConfig.x),
        () => options.setDouble('overlayY', overlayConfig.y),
        () => options.setDouble('overlayWidth', overlayConfig.width),
        () => options.setDouble('overlayHeight', overlayConfig.height),
        () => options.setString('overlayFontFamily', overlayConfig.fontFamily),
        () => options.setInt(
            'overlayFontColor', overlayConfig.fontColor.toARGB32()),
        () => options.setInt('overlayFontHeight', overlayConfig.fontHeight),
        () => options.setInt(
            'overlayBackgroundColor', overlayConfig.backgroundColor.toARGB32()),
      ]);
}
