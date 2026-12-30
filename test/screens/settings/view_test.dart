import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/audio/audio_devices_controller.dart';
import 'package:telepathy/controllers/audio/audio_settings_controller.dart';
import 'package:telepathy/controllers/interface_controller.dart';
import 'package:telepathy/controllers/network_settings_controller.dart';
import 'package:telepathy/controllers/preferences_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/controllers/statistics_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/screens/settings/header.dart';
import 'package:telepathy/screens/settings/logs.dart';
import 'package:telepathy/screens/settings/menu.dart';
import 'package:telepathy/screens/settings/sections/audio_video.dart';
import 'package:telepathy/screens/settings/sections/general.dart';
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

  testWidgets('every section can be reached on a phone in landscape',
      (WidgetTester tester) async {
    await _pumpSettingsPage(tester,
        maxWidth: 640, window: const Size(640, 360));

    await tester.scrollUntilVisible(find.text('View Log'), 50,
        scrollable: find.descendant(
            of: find.byType(SettingsMenu), matching: find.byType(Scrollable)));
    await tester.tap(find.text('View Log'));
    await tester.pump();

    expect(find.byType(LogsSettings), findsOneWidget);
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
    await tester.pump(const Duration(milliseconds: 50));

    expect(tester.getTopLeft(find.byType(SettingsMenu)).dx, 0,
        reason: 'the menu does not start to leave');
  });

  testWidgets('a page exactly 600 px wide has the narrow menu',
      (WidgetTester tester) async {
    await _pumpSettingsPage(tester, maxWidth: 600);
    expect(find.byType(SettingsMenu), findsNothing);
    expect(tester.getTopLeft(find.text('Primary Color')).dx, lessThan(200),
        reason: 'no room is kept for a menu that is closed');

    await _openMenu(tester);
    expect(find.byType(SettingsMenu), findsOneWidget);

    await tester.tap(find.text('Audio & Video'));
    await tester.pumpAndSettle();
    expect(find.text('Audio Options'), findsOneWidget);

    await tester.tapAt(const Offset(850, 800));
    await tester.pump();
    expect(find.byType(SettingsMenu), findsNothing);
  });

  testWidgets('a page resized across the breakpoint keeps a usable menu',
      (WidgetTester tester) async {
    final ValueNotifier<double> width = ValueNotifier<double>(700);
    addTearDown(width.dispose);
    await _pumpSettingsPage(tester, maxWidth: 700, resizedTo: width);
    expect(find.byType(SettingsMenu), findsOneWidget);

    width.value = 500;
    await tester.pumpAndSettle();
    expect(find.byType(SettingsMenu), findsNothing,
        reason: 'a page that became narrow closes its menu');
    expect(tester.getTopLeft(find.text('Primary Color')).dx, lessThan(200));

    await _openMenu(tester);
    width.value = 700;
    await tester.pumpAndSettle();
    expect(find.byType(SettingsMenu), findsOneWidget);
    expect(_menuButton, findsNothing);
    await tester.tapAt(const Offset(850, 800));
    await tester.pump();
    expect(find.byType(SettingsMenu), findsOneWidget,
        reason: 'the menu of a wide page stays');

    width.value = 500;
    await tester.pumpAndSettle();
    expect(find.byType(SettingsMenu), findsNothing);

    width.value = 700;
    await tester.pumpAndSettle();
    expect(find.byType(SettingsMenu), findsOneWidget);
    expect(tester.getTopLeft(find.text('Primary Color')).dx, greaterThan(200),
        reason: 'the content makes room for the menu again');
  });

  testWidgets('the menu slides in from the edge and out again',
      (WidgetTester tester) async {
    double menuLeft() => tester.getTopLeft(find.byType(SettingsMenu)).dx;
    final ValueNotifier<double> width = ValueNotifier<double>(500);
    addTearDown(width.dispose);
    await _pumpSettingsPage(tester, maxWidth: 500, resizedTo: width);

    await tester.tap(_menuButton);
    await tester.pump();
    expect(menuLeft(), lessThan(-150));
    await tester.pump(const Duration(milliseconds: 50));
    expect(menuLeft(), inExclusiveRange(-200, 0));
    await tester.pumpAndSettle();
    expect(menuLeft(), 0);

    // It starts from outside again the next time.
    await tester.tap(_menuButton);
    await tester.pumpAndSettle();
    await tester.tap(_menuButton);
    await tester.pump();
    expect(menuLeft(), lessThan(-150));
    await tester.tap(_menuButton);
    await tester.pumpAndSettle();

    width.value = 700;
    await tester.pump();
    expect(menuLeft(), lessThan(-150));
    await tester.pumpAndSettle();
    expect(menuLeft(), 0, reason: 'a page that became wide shows its menu');
  });

  testWidgets('a wide page starts with its menu in place',
      (WidgetTester tester) async {
    await _pumpSettingsPage(tester, maxWidth: 700);
    expect(tester.getTopLeft(find.byType(SettingsMenu)).dx, 0);
    expect(tester.hasRunningAnimations, isFalse);
  });

  testWidgets('an open narrow menu takes the keyboard',
      (WidgetTester tester) async {
    await _pumpSettingsPage(tester, maxWidth: 500);
    await _openMenu(tester);

    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pumpAndSettle();

    final BuildContext focused = FocusManager.instance.primaryFocus!.context!;
    expect(
        focused.findAncestorWidgetOfExactType<SettingsMenu>() ??
            focused.findAncestorWidgetOfExactType<SettingsHeader>(),
        isNotNull,
        reason: 'Tab goes on from the menu');
    expect(find.byType(SettingsMenu), findsOneWidget);
  });

  testWidgets('each section gets the width it needs',
      (WidgetTester tester) async {
    tester.view.devicePixelRatio = 1;
    Future<double> widthOf(String section, Type content) async {
      await tester.tap(find.text(section));
      await tester.pumpAndSettle();
      return tester.getSize(find.byType(content)).width;
    }

    await _pumpSettingsPage(tester, maxWidth: 1600);
    tester.view.physicalSize = const Size(2600, 900);
    await tester.pumpAndSettle();

    expect(await widthOf('General', GeneralSettings), 650);
    expect(await widthOf('View Log', LogsSettings), 2000);
    expect(await widthOf('Audio & Video', AVSettings), 650);
  });

  testWidgets('the menu leads to the overlay only where there is one',
      (WidgetTester tester) async {
    final List<SettingsSection> chosen = <SettingsSection>[];
    for (final bool hasOverlay in <bool>[false, true]) {
      await pumpPageInShell(
        tester,
        SettingsMenu(
          selected: SettingsSection.general,
          onSectionSelected: chosen.add,
          showOverlayItem: hasOverlay,
        ),
      );
      expect(find.text('View Log'), findsOneWidget);
      expect(find.text('Overlay'), hasOverlay ? findsOneWidget : findsNothing);
    }

    await tester.tap(find.text('Overlay'));
    expect(chosen, <SettingsSection>[SettingsSection.overlay]);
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
  ValueListenable<double>? resizedTo,
  Size window = const Size(900, 900),
}) async {
  final options = SharedPreferencesAsync();
  final audioSettingsController = AudioSettingsController(options: options);
  await audioSettingsController.init();
  final preferencesController = PreferencesController(options: options);
  await preferencesController.init();
  final interfaceController = InterfaceController(options: options);
  await interfaceController.init();
  final telepathy = _FakeTelepathy();

  // With [resizedTo] the page keeps its state while its width changes, as it
  // does when the window is resized.
  final page = TestPage(
    child: resizedTo == null
        ? SettingsPage(
            constraints: BoxConstraints(maxWidth: maxWidth, maxHeight: 900),
          )
        : ValueListenableBuilder<double>(
            valueListenable: resizedTo,
            builder: (BuildContext context, double width, _) => SettingsPage(
              constraints: BoxConstraints(maxWidth: width, maxHeight: 900),
            ),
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
    size: window,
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
    codecConfig = const CodecConfig(
        enabled: true, vbr: true, residualBits: 5, vbrEffort: 0);
    screenshareConfig = _FakeScreenshareConfig();
  }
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
