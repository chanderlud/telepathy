import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/widgets.dart' hide Overlay;
import 'package:flutter_driver/driver_extension.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/app.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust_init.dart'
    if (dart.library.js_interop) 'package:telepathy/core/rust_init_web.dart';
import 'package:telepathy/core/testing/mock_backend.dart';
import 'package:window_manager/window_manager.dart';

/// The active mock scenario, set with
/// `--dart-define=MOCK_SCENARIO=<demo|room-active|empty>`.
const String mockScenario =
    String.fromEnvironment('MOCK_SCENARIO', defaultValue: 'demo');

/// Mock-mode entrypoint: boots the real app UI against the fake backend in
/// `lib/core/testing/mock_backend.dart` — no network, seeded demo data, and
/// mocked calls, sessions, and contacts. The bundled Rust library is still
/// loaded because the settings screens hold Rust-backed configuration types
/// (network, codec, screenshare). Used for visual iteration and headless QA (see
/// `scripts/run-linux-debug.sh`, which selects this target via `TARGET`).
Future<void> main(List<String> args) async {
  enableFlutterDriverExtension();
  WidgetsFlutterBinding.ensureInitialized();
  if (!kIsWeb) {
    await windowManager.ensureInitialized();
  }
  await initRust();

  SharedPreferencesAsyncPlatform.instance =
      InMemorySharedPreferencesAsync.empty();
  final SharedPreferencesAsync options = SharedPreferencesAsync();
  // Mock mode never touches the network, including the launch update check.
  await options.setBool('automaticUpdateChecks', false);

  final MockAppContext mock =
      await createMockAppContext(scenario: mockScenario, options: options);

  final AudioSettingsController audioSettingsController =
      AudioSettingsController(options: options);
  await audioSettingsController.init();

  final NetworkSettingsController networkSettingsController =
      NetworkSettingsController(options: options);
  await networkSettingsController.init();

  final PreferencesController preferencesController =
      PreferencesController(options: options);
  await preferencesController.init();

  final InterfaceController interfaceController =
      InterfaceController(options: options);
  await interfaceController.init();

  final StatisticsController statisticsController = StatisticsController();
  final ChatStateController chatStateController =
      ChatStateController(mock.soundPlayer, mock.stateController);
  final AudioDevices audioDevices = AudioDevices(telepathy: mock.telepathy);
  audioDevices.addListener(() => audioSettingsController.rememberDeviceNames(
        inputDevices: audioDevices.inputDevices,
        outputDevices: audioDevices.outputDevices,
      ));

  runApp(
    MultiProvider(
      providers: [
        ChangeNotifierProvider<ProfilesController>.value(
            value: mock.profilesController),
        ChangeNotifierProvider<AudioSettingsController>.value(
            value: audioSettingsController),
        ChangeNotifierProvider<NetworkSettingsController>.value(
            value: networkSettingsController),
        ChangeNotifierProvider<PreferencesController>.value(
            value: preferencesController),
        ChangeNotifierProvider<InterfaceController>.value(
            value: interfaceController),
        ChangeNotifierProvider<StateController>.value(
            value: mock.stateController),
        ChangeNotifierProvider<StatisticsController>.value(
            value: statisticsController),
        ChangeNotifierProvider<ChatStateController>.value(
            value: chatStateController),
        ChangeNotifierProvider<AudioDevices>.value(value: audioDevices),
        Provider<Telepathy>.value(value: mock.telepathy),
        Provider<SoundPlayer>.value(value: mock.soundPlayer),
        Provider<Overlay>.value(value: mock.overlay),
      ],
      child: const TelepathyApp(),
    ),
  );
}
