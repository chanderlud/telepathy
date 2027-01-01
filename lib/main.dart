import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart' hide Overlay;
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences/util/legacy_to_async_migration_util.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/app/app.dart';
import 'package:telepathy/app/app_providers.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/app/core_event_handler.dart';
import 'package:telepathy/core/calls/sound_effects.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/logging/frontend_errors.dart';
import 'package:telepathy/core/platform/io_shim.dart';
import 'package:telepathy/core/platform/page_exit.dart'
    if (dart.library.js_interop) 'package:telepathy/core/platform/page_exit_web.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/platform/rust_init.dart'
    if (dart.library.js_interop) 'package:telepathy/core/platform/rust_init_web.dart';
import 'package:telepathy/screens/terms/terms_gate.dart';
import 'package:window_manager/window_manager.dart';
import 'package:telepathy/core/rust/flutter/logging.dart';

Future<void> main(List<String> args) async {
  WidgetsFlutterBinding.ensureInitialized();
  if (isDesktopPlatform) {
    await windowManager.ensureInitialized();
  }

  try {
    await initRust();
  } catch (e, st) {
    debugPrint('RustLib.init failed: $e');
    debugPrint('$st');
    rethrow;
  }

  rustSetUp();
  createLogStream().listen((message) {
    DebugConsole.log(message);
  });
  // keep frontend failures in the trace file beside the backend's events
  reportFrontendErrorsTo(
      (level, message) => logFrontend(level: level, message: message));

  final legacy = await SharedPreferences.getInstance();

  await migrateLegacySharedPreferencesToSharedPreferencesAsyncIfNecessary(
    legacySharedPreferencesInstance: legacy,
    sharedPreferencesAsyncOptions: const SharedPreferencesOptions(),
    migrationCompletedKey: 'prefs_migrated_to_async_v1',
  );
  final SharedPreferencesAsync options = SharedPreferencesAsync();

  runApp(TermsGate(
    startOffline: !kIsWeb &&
        defaultTargetPlatform == TargetPlatform.macOS &&
        const bool.fromEnvironment('MAC_APP_STORE'),
    options: options,
    start: (privacyChanged) => _start(args, options, privacyChanged),
  ));
}

Future<Widget> _start(List<String> args, SharedPreferencesAsync options,
    bool privacyChanged) async {
  const storage = FlutterSecureStorage();
  final ProfilesController profilesController =
      ProfilesController(storage: storage, options: options);
  await profilesController.init(args);

  final AudioSettingsController audioSettingsController =
      AudioSettingsController(options: options);
  await audioSettingsController.init();

  final NetworkSettingsController networkSettingsController =
      NetworkSettingsController(options: options);
  await networkSettingsController.init();

  final PreferencesController preferencesController =
      PreferencesController(options: options);
  await preferencesController.init();

  final StateController stateController = StateController();
  final StatisticsController statisticsController = StatisticsController();

  final Overlay overlay = await Overlay.newInstance(
    enabled: networkSettingsController.overlayConfig.enabled,
    x: networkSettingsController.overlayConfig.x.round(),
    y: networkSettingsController.overlayConfig.y.round(),
    width: networkSettingsController.overlayConfig.width.round(),
    height: networkSettingsController.overlayConfig.height.round(),
    fontHeight: networkSettingsController.overlayConfig.fontHeight,
    backgroundColor:
        networkSettingsController.overlayConfig.backgroundColor.toARGB32(),
    fontColor: networkSettingsController.overlayConfig.fontColor.toARGB32(),
  );

  final soundPlayer =
      SoundPlayer(outputVolume: audioSettingsController.soundVolume);
  unawaited(soundPlayer.updateOutputDevice(
      deviceId: audioSettingsController.outputDeviceId));
  soundPlayer.updateOutputVolume(volume: audioSettingsController.soundVolume);

  ArcHost host = soundPlayer.host();

  final chatStateController = ChatStateController(soundPlayer, stateController);

  final CoreEventHandler events = CoreEventHandler(
    profilesController: profilesController,
    stateController: stateController,
    statisticsController: statisticsController,
    chatStateController: chatStateController,
    soundPlayer: soundPlayer,
  );
  final Telepathy telepathy = Telepathy(
      host: host,
      networkSettings: networkSettingsController.networkSettings,
      screenshareConfig: networkSettingsController.screenshareConfig,
      overlay: overlay,
      codecConfig: networkSettingsController.codecConfig,
      onEvent: events.handle);
  events.telepathy = telepathy;
  // Otherwise the others in the call would wait until the connection times out.
  onPageExit(() => unawaited(telepathy.endCall()));
  if (kIsWeb) unawaited(loadShortSounds());
  // The backend writes some settings its own way, and replaces stored ones it cannot
  // read by the defaults.
  networkSettingsController.networkSettings = telepathy.networkSettings();

  await startBackend(
    telepathy,
    profiles: profilesController,
    audioSettings: audioSettingsController,
    preferences: preferencesController,
  );

  final audioDevices = AudioDevices(telepathy: telepathy);
  audioDevices.addListener(() => audioSettingsController.rememberDeviceNames(
        inputDevices: audioDevices.inputDevices,
        outputDevices: audioDevices.outputDevices,
      ));

  final InterfaceController interfaceController =
      InterfaceController(options: options);
  await interfaceController.init();

  return MultiProvider(
    providers: appProviders(
      profilesController: profilesController,
      audioSettingsController: audioSettingsController,
      networkSettingsController: networkSettingsController,
      preferencesController: preferencesController,
      interfaceController: interfaceController,
      stateController: stateController,
      statisticsController: statisticsController,
      chatStateController: chatStateController,
      audioDevices: audioDevices,
      telepathy: telepathy,
      soundPlayer: soundPlayer,
      overlay: overlay,
    ),
    child: TelepathyApp(privacyChanged: privacyChanged),
  );
}

/// Gives [telepathy] the active profile, starts it, and hands it the settings
/// that were stored in an earlier run.
Future<void> startBackend(
  Telepathy telepathy, {
  required ProfilesController profiles,
  required AudioSettingsController audioSettings,
  required PreferencesController preferences,
}) async {
  // The manager dials these contacts itself. It needs them before it starts, or
  // a contact that connects early would be refused.
  await telepathy.setIdentity(
    key: profiles.keypair,
    contacts: profiles.contacts.values
        .map((Contact contact) => contact.pubClone())
        .toList(),
    blocked: profiles.blocked.keys.toList(),
  );
  await telepathy.startManager();

  telepathy.setRmsThreshold(decimal: audioSettings.inputSensitivity);
  telepathy.setInputVolume(decibel: audioSettings.inputVolume);
  telepathy.setOutputVolume(decibel: audioSettings.outputVolume);
  telepathy.setDenoise(denoise: audioSettings.useDenoise);
  telepathy.setPlayCustomRingtones(play: preferences.playCustomRingtones);
  unawaited(telepathy.setInputDevice(deviceId: audioSettings.inputDeviceId));
  unawaited(telepathy.setOutputDevice(deviceId: audioSettings.outputDeviceId));
  await preferences.restoreCustomRingtone(telepathy);
  telepathy.setEfficiencyMode(enabled: preferences.efficiencyMode);
  await audioSettings.restoreDenoiseModel(telepathy);
}
