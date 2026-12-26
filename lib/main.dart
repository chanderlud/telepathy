import 'dart:async';

import 'package:flutter/widgets.dart' hide Overlay;
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences/util/legacy_to_async_migration_util.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/app.dart';
import 'package:telepathy/app_providers.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/unseen_call.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/rust_init.dart'
    if (dart.library.js_interop) 'package:telepathy/core/rust_init_web.dart';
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

  // get logs from rust
  rustSetUp();
  createLogStream().listen((message) {
    DebugConsole.log(message);
  });
  // keep frontend failures in the trace file beside the backend's events
  reportFrontendErrorsTo(
      (level, message) => logFrontend(level: level, message: message));

  const storage = FlutterSecureStorage();

  final legacy = await SharedPreferences.getInstance();

  await migrateLegacySharedPreferencesToSharedPreferencesAsyncIfNecessary(
    legacySharedPreferencesInstance: legacy,
    sharedPreferencesAsyncOptions: const SharedPreferencesOptions(),
    migrationCompletedKey: 'prefs_migrated_to_async_v1',
  );
  final SharedPreferencesAsync options = SharedPreferencesAsync();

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

  // The callbacks below reach the backend that they are passed to.
  late final Telepathy telepathy;

  /// The prompts whose dialog waits for the backend to end them.
  final Map<int, Completer<void>> promptClosed = <int, Completer<void>>{};

  /// called when there is an incoming call
  Future<void> incomingCall(IncomingCall call) async {
    final Completer<void> closed =
        promptClosed[call.promptId] = Completer<void>();
    bool accept = false;
    Contact? contact;
    try {
      contact = profilesController.contactWithPeerId(call.peerId);

      if (stateController.hasLiveCall) {
        return;
      } else if (contact == null) {
        DebugConsole.warn('contact is null');
        return;
      }

      FlutterSoundHandle? handle = await playIncomingRingtone(
        player: soundPlayer,
        customRingtone: call.ringtone,
      );

      try {
        if (navigatorKey.currentState == null ||
            !navigatorKey.currentState!.mounted) {
          return;
        }

        accept = await confirmIncomingCall(
          navigatorKey.currentState!.context,
          contact,
          closed.future,
          stopRinging: () => handle?.cancel(),
        );
      } finally {
        handle?.cancel();
      }
    } finally {
      promptClosed.remove(call.promptId);
      // The prompt is always answered, so a prompt that failed to open is
      // declined. The answer and the state change share one turn of the event
      // loop, so no event of the call can arrive between them. The backend
      // refuses the answer once the offer ended; there is no call to show then.
      final bool open =
          telepathy.answerCall(promptId: call.promptId, accept: accept);
      if (accept && open && contact != null) {
        // Move through the same connecting->active gate the outgoing
        // path uses.
        stateController.setAcceptedCall(contact, call.promptId);
      }
    }
  }

  /// called when the offer behind a prompt has ended
  void incomingCallClosed(int promptId) {
    promptClosed[promptId]?.complete();
  }

  /// called when the call state changes
  Future<void> callState(int callId, CallState state) async {
    if (await isForUnseenCall(callId, state,
        stateController: stateController, telepathy: telepathy)) {
      return;
    }

    // ensure the outgoing sound has been canceled as the call is now active
    outgoingSoundHandle?.cancel();
    List<int> bytes;

    switch (state) {
      case CallState_Connected():
        // Distinguish a first promotion (connecting -> active) from an
        // already-active room (e.g. after a `Waiting` event promoted the
        // pending slot first). The start future can resolve after this
        // callback, so it must not own promotion.
        if (!stateController.handleConnectedEvent()) {
          return;
        }
        bytes = await readSeaBytes('connected');
        if (stateController.callId != callId ||
            stateController.callLifecycle != CallLifecycle.active) {
          return;
        }
      case CallState_Waiting():
        // Rooms can wait for peers without a Connected callback. Promote the
        // pending room so its normal call controls, including hangup, render.
        stateController.promotePendingCall();
        stateController.setStatus('Waiting for peers');
        return;
      case CallState_RoomJoin():
        stateController.roomJoin(state.field0);
        return; // TODO add room join sound
      case CallState_RoomLeave():
        stateController.roomLeave(state.field0);
        return; // TODO add room leave sound
      case CallState_CallEnded():
        // Local hangup remains in `ending` until endCall confirms backend slot
        // release. Its trailing event must not clear that gate early.
        final localHangup =
            stateController.callLifecycle == CallLifecycle.ending;
        if (localHangup) {
          return;
        }
        stateController.endOfCall();
        bytes = await readSeaBytes('call_ended');

        if (!localHangup &&
            state.field0.isNotEmpty &&
            navigatorKey.currentState != null &&
            navigatorKey.currentState!.mounted) {
          showErrorDialog(
              navigatorKey.currentState!.context,
              state.field1 ? 'Call failed (remote)' : 'Call failed',
              state.field0);
        }
    }

    otherSoundHandle = await playSoundEffect(
      player: soundPlayer,
      bytes: bytes,
      sound: state is CallState_Connected ? 'connected' : 'call-ended',
    );
  }

  /// The backend reports every event here, in order. A handler that throws
  /// costs the event it was called for.
  Future<void> onEvent(CoreEvent event) async {
    switch (event) {
      case CoreEvent_IncomingCall(:final field0):
        await incomingCall(field0);
      case CoreEvent_IncomingCallClosed(:final promptId):
        incomingCallClosed(promptId);
      case CoreEvent_Call(:final callId, :final state):
        await callState(callId, state);
      case CoreEvent_Session(:final peerId, :final status):
        stateController.updateSession((peerId, status));
      case CoreEvent_Statistics(:final field0):
        statisticsController.setStatistics(field0);
      case CoreEvent_Chat(:final field0):
        await chatStateController.messageReceived(field0);
      case CoreEvent_Manager(:final field0):
        stateController.setSessionManager(field0);
      case CoreEvent_Video(:final field0):
        stateController.videoLifecycle(field0);
    }
  }

  telepathy = Telepathy(
      host: host,
      networkSettings: networkSettingsController.networkSettings,
      screenshareConfig: networkSettingsController.screenshareConfig,
      overlay: overlay,
      codecConfig: networkSettingsController.codecConfig,
      onEvent: onEvent);
  // The backend writes some settings its own way, and replaces stored ones it cannot
  // read by the defaults.
  networkSettingsController.networkSettings = telepathy.networkSettings();

  // The manager dials these contacts itself. It needs them before it starts, or
  // a contact that connects early would be refused.
  await telepathy.setIdentity(
    key: profilesController.keypair,
    contacts: profilesController.contacts.values
        .map((Contact contact) => contact.pubClone())
        .toList(),
  );
  await telepathy.startManager();

  final audioDevices = AudioDevices(telepathy: telepathy);
  audioDevices.addListener(() => audioSettingsController.rememberDeviceNames(
        inputDevices: audioDevices.inputDevices,
        outputDevices: audioDevices.outputDevices,
      ));

  // apply options to the instance
  telepathy.setRmsThreshold(decimal: audioSettingsController.inputSensitivity);
  telepathy.setInputVolume(decibel: audioSettingsController.inputVolume);
  telepathy.setOutputVolume(decibel: audioSettingsController.outputVolume);
  telepathy.setDenoise(denoise: audioSettingsController.useDenoise);
  telepathy.setPlayCustomRingtones(
      play: preferencesController.playCustomRingtones);
  unawaited(telepathy.setInputDevice(
      deviceId: audioSettingsController.inputDeviceId));
  unawaited(telepathy.setOutputDevice(
      deviceId: audioSettingsController.outputDeviceId));
  await preferencesController.restoreCustomRingtone(telepathy);
  telepathy.setEfficiencyMode(enabled: preferencesController.efficiencyMode);

  if (audioSettingsController.denoiseModel != null) {
    unawaited(
        updateDenoiseModel(audioSettingsController.denoiseModel, telepathy));
  }

  final InterfaceController interfaceController =
      InterfaceController(options: options);
  await interfaceController.init();

  runApp(
    MultiProvider(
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
      child: const TelepathyApp(),
    ),
  );
}
