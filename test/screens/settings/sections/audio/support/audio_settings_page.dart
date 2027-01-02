import 'dart:async';
import 'dart:ui' show Tristate;

import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/screens/settings/sections/audio/audio_settings.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../../support/control_finders.dart';
import '../../../../../support/test_page.dart';

Future<void> pumpAudioSettings(
  WidgetTester tester,
  FakeAudioDevices audioDevices,
  FakeAudioSettingsController audioSettingsController, {
  FakePreferencesController? preferencesController,
  FakeNetworkSettingsController? networkSettingsController,
  FakeSoundPlayer? player,
  StateController? stateController,
  double width = 800,
  Size? size,
}) {
  final telepathy = audioDevices.telepathy as FakeTelepathy;
  return pumpPageInShell(
    tester,
    SingleChildScrollView(
      child: SizedBox(
        width: width,
        child: AudioSettings(
          constraints: BoxConstraints(maxWidth: width, maxHeight: 2000),
        ),
      ),
    ),
    size: size,
    providers: [
      ChangeNotifierProvider<StateController>.value(
          value: stateController ?? StateController()),
      ChangeNotifierProvider<AudioSettingsController>.value(
        value: audioSettingsController,
      ),
      ChangeNotifierProvider<PreferencesController>.value(
        value: preferencesController ?? FakePreferencesController(),
      ),
      ChangeNotifierProvider<NetworkSettingsController>.value(
        value: networkSettingsController ?? FakeNetworkSettingsController(),
      ),
      ChangeNotifierProvider<AudioDevices>.value(value: audioDevices),
      ChangeNotifierProvider<StatisticsController>.value(
        value: StatisticsController(),
      ),
      Provider<Telepathy>.value(value: telepathy),
      Provider<SoundPlayer>.value(value: player ?? FakeSoundPlayer()),
    ],
  );
}

/// The switch whose accessible name is [label].
Finder toggleLabelled(String label) => findSemanticsOwner(
      (SemanticsData data) =>
          data.flagsCollection.isToggled != Tristate.none &&
          data.label == label,
      description: 'switch "$label"',
    );

/// The slider whose accessible name is [label].
Finder sliderLabelled(String label) => findSemanticsOwner(
      (SemanticsData data) =>
          data.flagsCollection.isSlider && data.label == label,
      description: 'slider "$label"',
    );

/// Opens the device selector labelled [label] and picks [option] from its
/// menu, the way a user changes devices.
Future<void> selectDevice(
  WidgetTester tester,
  String label,
  String option,
) =>
    selectOption(tester, find.text(label), option);

/// Opens the select containing [trigger] and picks [option] from its menu.
Future<void> selectOption(
  WidgetTester tester,
  Finder trigger,
  String option,
) async {
  await tester.tap(buttonOf(trigger));
  await tester.pumpAndSettle();
  await tester.tap(find.descendant(
    of: find.byType(TpMenuItem),
    matching: find.text(option).hitTestable(),
  ));
  await tester.pumpAndSettle();
}

class FakeAudioDevices extends AudioDevices {
  List<AudioDevice> _inputDevices = [];
  List<AudioDevice> _outputDevices = [];
  bool _hasLoadedDevices = false;

  FakeAudioDevices({required super.telepathy});

  @override
  List<AudioDevice> get inputDevices =>
      [const AudioDevice(name: 'Default', id: ''), ..._inputDevices];

  @override
  List<AudioDevice> get outputDevices =>
      [const AudioDevice(name: 'Default', id: ''), ..._outputDevices];

  @override
  bool get hasLoadedDevices => _hasLoadedDevices;

  void publish({
    List<AudioDevice>? inputDevices,
    List<AudioDevice>? outputDevices,
    bool? hasLoadedDevices,
  }) {
    _inputDevices = inputDevices ?? _inputDevices;
    _outputDevices = outputDevices ?? _outputDevices;
    _hasLoadedDevices = hasLoadedDevices ?? _hasLoadedDevices;
    notifyListeners();
  }

  bool updating = false;

  @override
  void pauseUpdates() => updating = false;

  @override
  void startUpdates() => updating = true;
}

class FakeAudioSettingsController extends AudioSettingsController {
  FakeAudioSettingsController() : super(options: SharedPreferencesAsync()) {
    outputVolume = 0;
    inputVolume = 0;
    soundVolume = -10;
    inputSensitivity = -16;
    useDenoise = true;
    denoiseModel = 'Vanilla';
    outputDeviceId = null;
    inputDeviceId = null;
  }
}

class FakePreferencesController extends PreferencesController {
  FakePreferencesController() : super(options: SharedPreferencesAsync()) {
    playCustomRingtones = true;
    customRingtoneFile = null;
    efficiencyMode = false;
  }
}

class FakeNetworkSettingsController extends NetworkSettingsController {
  FakeNetworkSettingsController() : super(options: SharedPreferencesAsync()) {
    codecConfig = const CodecConfig(
        enabled: true, vbr: true, residualBits: 5, vbrEffort: 0);
  }
}

class FakeSoundPlayer implements SoundPlayer {
  final List<double> volumes = <double>[];

  @override
  bool get isDisposed => false;

  @override
  void dispose() {}

  @override
  ArcHost host() {
    throw UnimplementedError();
  }

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) {
    throw UnimplementedError();
  }

  final List<String?> outputDevices = <String?>[];

  @override
  Future<void> updateOutputDevice({String? deviceId}) async =>
      outputDevices.add(deviceId);

  @override
  void updateOutputVolume({required double volume}) => volumes.add(volume);
}

class FakeTelepathy implements Telepathy {
  final Completer<void> _audioTestCompleter = Completer<void>();
  final List<bool> efficiencyModeCalls = <bool>[];
  final List<bool> denoiseCalls = <bool>[];

  @override
  bool get isDisposed => false;

  @override
  void dispose() {}

  @override
  bool answerCall({required int promptId, required bool accept}) => false;

  @override
  Future<void> audioTest() {
    audioTests++;
    return _audioTestCompleter.future;
  }

  int audioTests = 0;

  void completeAudioTestError() {
    _audioTestCompleter.completeError(
      const DartError(message: 'microphone unavailable'),
    );
  }

  @override
  ChatMessage buildChat({
    required Contact contact,
    required String text,
    required List<(String, Uint8List)> attachments,
  }) {
    throw UnimplementedError();
  }

  int endedCalls = 0;

  /// Holds the answer to [endCall] after the audio test it ended is over.
  Future<void>? endCallAnswer;

  @override
  Future<void> endCall({int? callId}) async {
    endedCalls++;
    if (audioTests > 0 && !_audioTestCompleter.isCompleted) {
      _audioTestCompleter.complete();
    }
    await endCallAnswer;
  }

  @override
  Future<int?> joinRoom({
    required List<String> memberStrings,
    required StartOperation operation,
  }) async =>
      null;

  @override
  Future<(List<AudioDevice>, List<AudioDevice>)> listDevices() async =>
      (<AudioDevice>[], <AudioDevice>[]);

  @override
  StartOperation newStartOperation() => throw UnimplementedError();

  @override
  void pauseStatistics() {}

  @override
  NetworkSettings networkSettings() =>
      const NetworkSettings(listenPort: 0, bindAddresses: <String>['0.0.0.0']);

  @override
  Future<AppliedNetworkSettings> applyNetworkSettings(
          {required NetworkSettings settings}) async =>
      AppliedNetworkSettings(settings: settings);

  final List<CodecConfig> codecConfigs = <CodecConfig>[];

  @override
  void setCodecConfig({required CodecConfig config}) =>
      codecConfigs.add(config);

  @override
  Future<void> restartManager() async {}

  @override
  Future<PreparedIdentitySwitch> prepareIdentitySwitch(
          {required List<int> targetKey,
          required List<Contact> targetContacts,
          required List<String> targetBlocked}) async =>
      throw UnimplementedError();

  @override
  void resumeStatistics() {}

  @override
  Future<void> sendChat({required ChatMessage message}) async {}

  @override
  void setContactOutputVolume({required Contact contact}) {}

  @override
  void setMemberOutputVolume(
      {required String peerId, required double decibel}) {}

  @override
  void setDeafened({required bool deafened}) {}

  @override
  void setDenoise({required bool denoise}) => denoiseCalls.add(denoise);

  @override
  void setEfficiencyMode({required bool enabled}) =>
      efficiencyModeCalls.add(enabled);

  @override
  Future<void> setIdentity(
      {required List<int> key,
      required List<Contact> contacts,
      required List<String> blocked}) async {}

  @override
  void updateContact({required Contact contact}) {}

  final List<String?> inputDevices = <String?>[];
  Future<void>? inputDeviceAnswer;

  @override
  Future<void> setInputDevice({String? deviceId}) async {
    inputDevices.add(deviceId);
    await inputDeviceAnswer;
  }

  @override
  void setInputVolume({required double decibel}) {}

  /// The noise suppression models handed over, null for the built-in one.
  final List<Uint8List?> models = <Uint8List?>[];

  @override
  Future<void> setModel({Uint8List? model}) async {
    await modelAnswer;
    if (refusedModel case final DartError error when model != null) throw error;
    models.add(model);
  }

  /// Why the core cannot use a model that is not built in.
  DartError? refusedModel;

  /// What the core waits for before it answers.
  Future<void>? modelAnswer;

  @override
  void setMuted({required bool muted}) {}

  final List<String?> outputDevices = <String?>[];
  Future<void>? outputDeviceAnswer;

  @override
  Future<void> setOutputDevice({String? deviceId}) async {
    outputDevices.add(deviceId);
    await outputDeviceAnswer;
  }

  @override
  void setOutputVolume({required double decibel}) {}

  final List<bool> playCustomRingtoneCalls = <bool>[];

  @override
  void setPlayCustomRingtones({required bool play}) =>
      playCustomRingtoneCalls.add(play);

  @override
  void setRmsThreshold({required double decimal}) {}

  @override
  void setCustomRingtone({Uint8List? ringtone}) {}

  @override
  Future<void> shutdown() async {}

  @override
  Future<int?> startCall({
    required Contact contact,
    required StartOperation operation,
  }) async =>
      null;

  @override
  Future<void> startManager() async {}

  @override
  Future<VideoStartOutcome> requestVideoSource({
    required Contact contact,
    required VideoSource source,
  }) async =>
      const VideoStartOutcome.noSession();

  @override
  Future<VideoStopOutcome> stopVideoSource({
    required VideoSessionIdentity identity,
  }) async =>
      VideoStopOutcome.notFound;

  @override
  Future<void> startSession({required Contact contact}) async {}

  @override
  Future<void> stopSession({required Contact contact}) async {}

  @override
  Future<void> blockPeer({required String peerId}) async {}

  @override
  void unblockPeer({required String peerId}) {}
}
