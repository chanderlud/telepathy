import 'dart:typed_data';

import 'package:flutter/widgets.dart' hide Overlay;
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/overlay.dart' as rust;
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/testing/mock_backend.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/screens/home/home_page.dart';

import 'app_shell_harness.dart';

/// Canvas sizes for the wide desktop and narrow phone layouts.
const Size wideCanvas = Size(1280, 800);
const Size narrowCanvas = Size(400, 800);

/// Finds an `SvgPicture.asset` by its asset name. Most icon buttons carry
/// no text, so the icon asset is a stable handle.
Finder svgAsset(String name) {
  final String assetName = 'assets/icons/$name';
  return find.byWidgetPredicate((Widget widget) =>
      widget is SvgPicture &&
      widget.bytesLoader is SvgAssetLoader &&
      (widget.bytesLoader as SvgAssetLoader).assetName == assetName);
}

/// Advances fake time in fixed steps so SVG decodes, route transitions, and
/// implicit animations finish. Fixed steps (never `pumpAndSettle`) keep
/// endless spinners, such as a connecting contact, on the same frame in
/// every run.
Future<void> settle(WidgetTester tester, {int steps = 8}) async {
  for (int i = 0; i < steps; i++) {
    await tester.pump(const Duration(milliseconds: 100));
  }
}

/// Opens the settings route through the gear button in the call controls,
/// the same way a user gets there.
Future<void> openSettings(WidgetTester tester) async {
  await tester.tap(svgAsset('Settings.svg'));
  await settle(tester);
}

/// The real app wired to the mock backend from lib/core/testing, the same
/// way lib/mock_main.dart boots it, with fakes only at the Rust bridge.
class MockApp {
  MockApp._({
    required this.mock,
    required this.telepathy,
    required this.options,
    required this.audioSettings,
    required this.preferences,
    required this.interface,
    required this.network,
    required this.statistics,
    required this.chat,
    required this.audioDevices,
    required this.overlay,
  });

  final MockAppContext mock;
  final MockAppTelepathy telepathy;
  final SharedPreferencesAsync options;
  final AudioSettingsController audioSettings;
  final PreferencesController preferences;
  final InterfaceController interface;
  final NetworkSettingsController network;
  final StatisticsController statistics;
  final ChatStateController chat;
  final AudioDevices audioDevices;
  final MockAppOverlay overlay;

  StateController get state => mock.stateController;
  ProfilesController get profiles => mock.profilesController;

  /// Boots [scenario] (`demo`, `room-active`, or `empty`). Call it inside
  /// the test body so the scenario's timers run on the fake clock.
  static Future<MockApp> create(String scenario) async {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);

    final SharedPreferencesAsync options = SharedPreferencesAsync();
    final MockAppContext mock =
        await createMockAppContext(scenario: scenario, options: options);
    final MockAppTelepathy telepathy =
        MockAppTelepathy(stateController: mock.stateController);

    final AudioSettingsController audioSettings =
        AudioSettingsController(options: options);
    await audioSettings.init();
    final PreferencesController preferences =
        PreferencesController(options: options);
    await preferences.init();
    final InterfaceController interface = InterfaceController(options: options);
    await interface.init();

    final NetworkSettingsController network =
        NetworkSettingsController(options: options)
          ..networkConfig = MockAppNetworkConfig()
          ..screenshareConfig = MockAppScreenshareConfig()
          ..codecConfig = MockAppCodecConfig()
          ..overlayConfig = OverlayConfig(
            enabled: true,
            x: 24,
            y: 24,
            width: 600,
            height: 38,
            fontFamily: 'Inconsolata',
            fontColor: const Color(0xFFFFFFFF),
            fontHeight: 36,
            backgroundColor: const Color(0xCC1E1B4B),
          );

    return MockApp._(
      mock: mock,
      telepathy: telepathy,
      options: options,
      audioSettings: audioSettings,
      preferences: preferences,
      interface: interface,
      network: network,
      statistics: StatisticsController(),
      chat: ChatStateController(mock.soundPlayer, mock.stateController),
      audioDevices: AudioDevices(telepathy: telepathy),
      overlay: MockAppOverlay(),
    );
  }

  List<SingleChildWidget> get providers => <SingleChildWidget>[
        ChangeNotifierProvider<ProfilesController>.value(value: profiles),
        ChangeNotifierProvider<AudioSettingsController>.value(
            value: audioSettings),
        ChangeNotifierProvider<PreferencesController>.value(value: preferences),
        ChangeNotifierProvider<InterfaceController>.value(value: interface),
        ChangeNotifierProvider<NetworkSettingsController>.value(value: network),
        ChangeNotifierProvider<StateController>.value(value: state),
        ChangeNotifierProvider<StatisticsController>.value(value: statistics),
        ChangeNotifierProvider<ChatStateController>.value(value: chat),
        ChangeNotifierProvider<AudioDevices>.value(value: audioDevices),
        Provider<Telepathy>.value(value: telepathy),
        Provider<SoundPlayer>.value(value: mock.soundPlayer),
        Provider<rust.Overlay>.value(value: overlay),
      ];

  /// Pumps [home] (the real home page by default) in the production shell
  /// at [size] and lets it settle.
  Future<void> pump(
    WidgetTester tester, {
    Size size = wideCanvas,
    Widget home = const HomePage(),
  }) async {
    await pumpInShell(tester, home, providers: providers, size: size);
    await settle(tester);
  }
}

/// [MockTelepathy] with realistic audio devices so the device dropdowns
/// have entries to show.
class MockAppTelepathy extends MockTelepathy {
  MockAppTelepathy({required super.stateController});

  @override
  Future<(List<AudioDevice>, List<AudioDevice>)> listDevices() async => (
        const <AudioDevice>[
          AudioDevice(
              name: 'Blue Yeti Stereo Microphone', id: 'alsa_input.usb-yeti'),
          AudioDevice(
              name: 'Built-in Audio Analog Stereo',
              id: 'alsa_input.pci-analog'),
          AudioDevice(
              name: 'Jabra Evolve2 65 Headset', id: 'bluez_input.jabra'),
        ],
        const <AudioDevice>[
          AudioDevice(
              name: 'Built-in Audio Analog Stereo',
              id: 'alsa_output.pci-analog'),
          AudioDevice(
              name: 'HDMI / DisplayPort 2 (LG UltraFine)',
              id: 'alsa_output.hdmi-2'),
          AudioDevice(
              name: 'Jabra Evolve2 65 Headset', id: 'bluez_output.jabra'),
        ],
      );
}

class MockAppNetworkConfig implements NetworkConfig {
  @override
  int getListenPort() => 40142;

  @override
  List<String> getBindAddresses() => const <String>['0.0.0.0', '::'];

  @override
  List<String>? getRelays() => null;

  @override
  String? getDnsEndpoint() => null;

  @override
  String? getDnsOriginDomain() => null;

  @override
  String? getPkarrRelay() => null;

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class MockAppScreenshareConfig implements ScreenshareConfig {
  @override
  Future<Capabilities> capabilities() async => MockAppCapabilities();

  @override
  Future<RecordingConfig?> recordingConfig() async => null;

  @override
  Uint8List toBytes() => Uint8List(0);

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class MockAppCapabilities implements Capabilities {
  @override
  List<String> encoders() =>
      const <String>['h264_vaapi', 'libx264', 'libvpx-vp9'];

  @override
  List<String> devices() => const <String>[':0.0+0,0', ':0.0+2560,0'];

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class MockAppCodecConfig implements CodecConfig {
  @override
  (bool, bool, double) toValues() => (true, true, 5.0);

  @override
  void setEnabled({required bool enabled}) {}

  @override
  void setVbr({required bool vbr}) {}

  @override
  void setResidualBits({required double residualBits}) {}

  /// The recommended beam-search effort, so the VBR effort row shows a
  /// realistic "2 (Recommended)" label.
  @override
  int vbrEffort() => 2;

  @override
  int maxVbrEffort() => 6;

  @override
  int recommendedVbrEffort() => 2;

  @override
  void setVbrEffort({required int effort}) {}

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

/// The Windows overlay bridge, reporting a 2560x1440 screen.
class MockAppOverlay implements rust.Overlay {
  @override
  (int, int) screenResolution() => (2560, 1440);

  @override
  Future<void> hide_() async {}

  @override
  Future<void> show_() async {}

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
