import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/audio_devices_controller.dart';
import 'package:telepathy/controllers/audio_settings_controller.dart';
import 'package:telepathy/controllers/interface_controller.dart';
import 'package:telepathy/controllers/network_settings_controller.dart';
import 'package:telepathy/controllers/preferences_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/controllers/statistics_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/screens/settings/header.dart';
import 'package:telepathy/screens/settings/menu.dart';
import 'package:telepathy/screens/settings/view.dart';

import '../../support/app_shell_harness.dart';
import '../../support/control_finders.dart';
import '../../support/test_page.dart';

void main() {
  setUp(() {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets('narrow menu dismisses on outside interaction',
      (WidgetTester tester) async {
    await _pumpSettingsPage(tester, maxWidth: 500);

    await _openMenu(tester);
    expect(find.byType(SettingsMenu), findsOneWidget);

    await tester.tapAt(const Offset(850, 800));
    await tester.pump();

    expect(find.byType(SettingsMenu), findsNothing);
  });

  testWidgets('narrow menu dismisses when focus leaves it',
      (WidgetTester tester) async {
    final outsideFocusNode = FocusNode();
    addTearDown(outsideFocusNode.dispose);
    await _pumpSettingsPage(
      tester,
      maxWidth: 500,
      outsideFocusNode: outsideFocusNode,
    );

    await _openMenu(tester);
    expect(find.byType(SettingsMenu), findsOneWidget);

    outsideFocusNode.requestFocus();
    await tester.pumpAndSettle();

    expect(outsideFocusNode.hasFocus, isTrue);
    expect(find.byType(SettingsMenu), findsNothing);
  });

  testWidgets('narrow menu keeps header and internal menu interactions',
      (WidgetTester tester) async {
    await _pumpSettingsPage(tester, maxWidth: 500);

    await _openMenu(tester);
    await tester.tap(_menuButton);
    await tester.pump();
    expect(find.byType(SettingsMenu), findsNothing);

    await _openMenu(tester);
    await tester.tap(find.text('Audio & Video'));
    await tester.pump();

    expect(find.byType(SettingsMenu), findsOneWidget);
  });

  testWidgets('wide menu stays visible after outside interaction',
      (WidgetTester tester) async {
    await _pumpSettingsPage(tester, maxWidth: 700);
    expect(find.byType(SettingsMenu), findsOneWidget);

    await tester.tapAt(const Offset(850, 800));
    await tester.pump();

    expect(find.byType(SettingsMenu), findsOneWidget);
  });

  testWidgets('menu items report selection and switch sections by keyboard',
      (WidgetTester tester) async {
    await _pumpSettingsPage(tester, maxWidth: 700);

    expect(
        tester.getSemantics(buttonOf(find.text('General'))),
        isSemantics(
            label: 'General',
            isButton: true,
            isSelected: true,
            hasSelectedState: true,
            hasEnabledState: true,
            isEnabled: true,
            isFocusable: true,
            hasTapAction: true,
            hasFocusAction: true));
    expect(
        tester.getSemantics(buttonOf(find.text('Audio & Video'))),
        isSemantics(
            label: 'Audio & Video',
            isButton: true,
            isSelected: false,
            hasSelectedState: true,
            hasEnabledState: true,
            isEnabled: true,
            isFocusable: true,
            hasTapAction: true,
            hasFocusAction: true));
    expect(find.text('Primary Color'), findsOneWidget);

    Focus.of(tester.element(find.text('Audio & Video'))).requestFocus();
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();

    expect(find.text('Audio Options'), findsOneWidget);
    expect(find.text('Primary Color'), findsNothing);
    expect(tester.getSemantics(buttonOf(find.text('Audio & Video'))),
        isSemantics(isSelected: true));
    expect(tester.getSemantics(buttonOf(find.text('General'))),
        isSemantics(isSelected: false));
  });
}

final Finder _menuButton = buttonOf(find.descendant(
  of: find.byType(SettingsHeader),
  matching: find.bySemanticsLabel('Menu'),
));

Future<void> _openMenu(WidgetTester tester) async {
  await tester.tap(_menuButton);
  await tester.pumpAndSettle();
}

Future<void> _pumpSettingsPage(
  WidgetTester tester, {
  required double maxWidth,
  FocusNode? outsideFocusNode,
}) async {
  final options = SharedPreferencesAsync();
  final audioSettingsController = AudioSettingsController(options: options);
  await audioSettingsController.init();
  final preferencesController = PreferencesController(options: options);
  await preferencesController.init();
  final interfaceController = InterfaceController(options: options);
  await interfaceController.init();
  final telepathy = _FakeTelepathy();

  final page = TestPage(
    child: SettingsPage(
      constraints: BoxConstraints(maxWidth: maxWidth, maxHeight: 900),
    ),
  );
  final home = outsideFocusNode == null
      ? page
      : Row(
          children: [
            Expanded(child: page),
            Focus(
              focusNode: outsideFocusNode,
              child: const SizedBox(width: 1, height: 1),
            ),
          ],
        );

  await pumpInShell(
    tester,
    home,
    size: const Size(900, 900),
    providers: [
      ChangeNotifierProvider<StateController>.value(value: StateController()),
      ChangeNotifierProvider<AudioSettingsController>.value(
        value: audioSettingsController,
      ),
      ChangeNotifierProvider<PreferencesController>.value(
        value: preferencesController,
      ),
      ChangeNotifierProvider<InterfaceController>.value(
        value: interfaceController,
      ),
      ChangeNotifierProvider<NetworkSettingsController>.value(
        value: _FakeNetworkSettingsController(options: options),
      ),
      ChangeNotifierProvider<AudioDevices>.value(
        value: _FakeAudioDevices(telepathy: telepathy),
      ),
      ChangeNotifierProvider<StatisticsController>.value(
        value: StatisticsController(),
      ),
      Provider<Telepathy>.value(value: telepathy),
      Provider<SoundPlayer>.value(value: _FakeSoundPlayer()),
    ],
  );
  await tester.pump();
}

class _FakeAudioDevices extends AudioDevices {
  _FakeAudioDevices({required super.telepathy});

  @override
  List<AudioDevice> get inputDevices => const [
        AudioDevice(name: 'Default', id: ''),
      ];

  @override
  List<AudioDevice> get outputDevices => const [
        AudioDevice(name: 'Default', id: ''),
      ];

  @override
  bool get hasLoadedDevices => false;

  @override
  void pauseUpdates() {}

  @override
  void startUpdates() {}
}

class _FakeNetworkSettingsController extends NetworkSettingsController {
  _FakeNetworkSettingsController({required super.options}) {
    codecConfig = _FakeCodecConfig();
    screenshareConfig = _FakeScreenshareConfig();
  }
}

class _FakeCodecConfig implements CodecConfig {
  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  void setEnabled({required bool enabled}) {}

  @override
  void setResidualBits({required double residualBits}) {}

  @override
  void setVbr({required bool vbr}) {}

  @override
  (bool, bool, double) toValues() => (true, true, 5);

  @override
  int maxVbrEffort() => 6;

  @override
  int recommendedVbrEffort() => 2;

  @override
  void setVbrEffort({required int effort}) {}

  @override
  int vbrEffort() => 0;
}

class _FakeScreenshareConfig implements ScreenshareConfig {
  @override
  Future<Capabilities> capabilities() async => _FakeCapabilities();

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  Future<RecordingConfig?> recordingConfig() async => null;

  @override
  Uint8List toBytes() => Uint8List(0);

  @override
  Future<void> updateRecordingConfig({
    required String encoder,
    required String device,
    required int bitrate,
    required int framerate,
    int? height,
  }) async {}

  @override
  Future<VideoCapabilities> videoCapabilities() async =>
      const VideoCapabilities(
        send: VideoCapabilityAvailability.available(),
        receive: VideoCapabilityAvailability.available(),
        sendSources: [],
        receiveFormats: [],
      );
}

class _FakeCapabilities implements Capabilities {
  @override
  List<String> devices() => const [];

  @override
  void dispose() {}

  @override
  List<String> encoders() => const [];

  @override
  bool get isDisposed => false;
}

class _FakeSoundPlayer implements SoundPlayer {
  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeTelepathy implements Telepathy {
  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
