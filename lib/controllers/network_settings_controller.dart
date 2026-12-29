import 'dart:convert';
import 'dart:ui';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/core/constants/audio_constants.dart';
import 'package:telepathy/core/constants/network_constants.dart';
import 'package:telepathy/core/constants/overlay_constants.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';

class NetworkSettingsController with ChangeNotifier {
  final SharedPreferencesAsync options;

  /// The settings in use, including any normalization by the backend.
  late NetworkSettings networkSettings;

  // Keep skipped addresses available for editing and for rollback after a refused save.
  NetworkSettings? _needsReview;
  NetworkSettings get savedNetworkSettings => _needsReview ?? networkSettings;
  bool get skippedServers => _needsReview != null;
  bool customDnsRemoved = false;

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
    final bool customRelays =
        await options.getBool('customRelaysEnabled') ?? false;
    final bool customPkarr =
        await options.getBool('customPkarrEnabled') ?? false;
    customDnsRemoved = await options.getBool('customDnsEnabled') ?? false;
    final List<String>? relays =
        customRelays ? await options.getStringList('relays') : null;
    final String? pkarrRelay =
        customPkarr ? await options.getString('pkarrRelay') : null;

    final saved = NetworkSettings(
      listenPort: await options.getInt('listenPort') ?? defaultListenPort,
      bindAddresses: bindAddresses == null || bindAddresses.isEmpty
          ? defaultBindAddresses
          : bindAddresses,
      relays: relays != null && relays.isNotEmpty ? relays : null,
      pkarrRelay: pkarrRelay,
    );
    final allowedRelays =
        saved.relays?.where((url) => isAllowedServerUrl(url: url)).toList();
    final allowedPkarr =
        pkarrRelay != null && isAllowedServerUrl(url: pkarrRelay)
            ? pkarrRelay
            : null;
    if (allowedRelays?.length == saved.relays?.length &&
        allowedPkarr == pkarrRelay) {
      _needsReview = null;
      return saved;
    }

    _needsReview = saved;
    return NetworkSettings(
      listenPort: saved.listenPort,
      bindAddresses: saved.bindAddresses,
      relays: allowedRelays != null && allowedRelays.isNotEmpty
          ? allowedRelays
          : null,
      pkarrRelay: allowedPkarr,
    );
  }

  Future<void> acknowledgeDnsRemoval() async {
    if (!customDnsRemoved) return;
    try {
      await options.clear(allowList: const {
        'customDnsEnabled',
        'dnsEndpoint',
        'dnsOriginDomain',
      });
      customDnsRemoved = false;
    } catch (error) {
      DebugConsole.warn('Failed to remove obsolete DNS settings: $error');
    }
  }

  /// Stores [settings] and hands them to the backend. Settings it cannot
  /// connect with yet are kept, and the result says why. An error restores the
  /// previous settings.
  Future<AppliedNetworkSettings> applyNetworkSettings(
    NetworkSettings settings, {
    required Telepathy telepathy,
  }) async {
    try {
      await _storeNetworkSettings(settings);
      final AppliedNetworkSettings applied =
          await telepathy.applyNetworkSettings(settings: settings);
      networkSettings = applied.settings;
      _needsReview = null;
      return applied;
    } catch (_) {
      try {
        await _storeNetworkSettings(savedNetworkSettings);
      } catch (error) {
        DebugConsole.error('failed to restore the network settings: $error');
      }
      rethrow;
    }
  }

  Future<void> _storeNetworkSettings(NetworkSettings settings) async {
    final NetworkSettings(:relays, :pkarrRelay) = settings;
    await options.setInt('listenPort', settings.listenPort);
    await options.setStringList('bindAddresses', settings.bindAddresses);

    await options.setBool('customRelaysEnabled', relays != null);
    if (relays != null) {
      await options.setStringList('relays', relays);
    } else {
      await options.remove('relays');
    }

    await options.setBool('customPkarrEnabled', pkarrRelay != null);
    if (pkarrRelay != null) {
      await options.setString('pkarrRelay', pkarrRelay);
    } else {
      await options.remove('pkarrRelay');
    }
  }

  Future<ScreenshareConfig> loadScreenshareConfig() async {
    final buffer = await options.getString('screenshareConfigBuffer');
    return await ScreenshareConfig.newInstance(
      buffer: buffer != null ? base64Decode(buffer) : [],
    );
  }

  Future<void> saveScreenshareConfig() async {
    await options.setString(
        'screenshareConfigBuffer', base64Encode(screenshareConfig.toBytes()));
  }

  Future<CodecConfig> loadCodecConfig() async {
    final int vbrEffort = await options.getInt('codecVbrEffort') ?? 0;
    return CodecConfig(
      enabled: await options.getBool('codecEnabled') ?? true,
      vbr: await options.getBool('codecVbr') ?? true,
      residualBits: await options.getDouble('codecResidualBits') ?? 5.0,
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
    final double bits =
        (residualBits ?? codecConfig.residualBits).clamp(2.0, 8.0);
    final CodecConfig updated = codecConfig = CodecConfig(
      enabled: enabled ?? codecConfig.enabled,
      vbr: vbr ?? codecConfig.vbr,
      residualBits: (bits * 10).round() / 10,
      vbrEffort: (vbrEffort ?? codecConfig.vbrEffort).clamp(0, maxVbrEffort),
    );
    notifyListeners();
    await options.setBool('codecEnabled', updated.enabled);
    await options.setBool('codecVbr', updated.vbr);
    await options.setDouble('codecResidualBits', updated.residualBits);
    await options.setInt('codecVbrEffort', updated.vbrEffort);
  }

  Future<OverlayConfig> loadOverlayConfig() async {
    try {
      return OverlayConfig(
        enabled:
            await options.getBool('overlayEnabled') ?? defaultOverlayEnabled,
        x: await options.getDouble('overlayX') ?? defaultOverlayX,
        y: await options.getDouble('overlayY') ?? defaultOverlayY,
        width: await options.getDouble('overlayWidth') ?? defaultOverlayWidth,
        height:
            await options.getDouble('overlayHeight') ?? defaultOverlayHeight,
        fontFamily: await options.getString('overlayFontFamily') ??
            defaultOverlayFontFamily,
        fontColor: Color(await options.getInt('overlayFontColor') ??
            defaultOverlayFontColor),
        fontHeight: await options.getInt('overlayFontHeight') ??
            defaultOverlayFontHeight,
        backgroundColor: Color(await options.getInt('overlayBackgroundColor') ??
            defaultOverlayFontBackgroundColor),
      );
    } on DartError catch (e) {
      DebugConsole.warn('invalid overlay config format: $e');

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

  Future<void> saveOverlayConfig() async {
    await options.setBool('overlayEnabled', overlayConfig.enabled);
    await options.setDouble('overlayX', overlayConfig.x);
    await options.setDouble('overlayY', overlayConfig.y);
    await options.setDouble('overlayWidth', overlayConfig.width);
    await options.setDouble('overlayHeight', overlayConfig.height);
    await options.setString('overlayFontFamily', overlayConfig.fontFamily);
    await options.setInt(
        'overlayFontColor', overlayConfig.fontColor.toARGB32());
    await options.setInt('overlayFontHeight', overlayConfig.fontHeight);
    await options.setInt(
        'overlayBackgroundColor', overlayConfig.backgroundColor.toARGB32());
  }
}
