import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/network_settings_controller.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/screens/settings/sections/screenshare_settings.dart';

import '../../../support/control_finders.dart';
import '../../../support/test_page.dart';

class _Capabilities extends Fake implements Capabilities {
  _Capabilities(this.captureDevices);

  final List<String> captureDevices;

  @override
  List<String> encoders() => ['h264'];

  @override
  List<String> devices() => captureDevices;
}

class _Config extends Fake implements ScreenshareConfig {
  _Config(this.captureDevices);

  final List<String> captureDevices;

  @override
  Future<Capabilities> capabilities() async => _Capabilities(captureDevices);

  @override
  Future<RecordingConfig?> recordingConfig() async => null;
}

void main() {
  for (final devices in [
    <String>[],
    ['gdigrab']
  ]) {
    testWidgets('fresh profile with capture devices $devices', (tester) async {
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
      final settings =
          NetworkSettingsController(options: SharedPreferencesAsync())
            ..screenshareConfig = _Config(devices);
      await pumpPageInShell(
        tester,
        const ScreenshareSettings(constraints: BoxConstraints(maxWidth: 650)),
        providers: [ChangeNotifierProvider.value(value: settings)],
      );
      await tester.pumpAndSettle();
      for (final label in ['Encoder', 'Capture Device', 'Framerate (FPS)']) {
        expect(semanticsLabelled(label), isEnabledControl(devices.isNotEmpty),
            reason: '$label selector');
      }
      final slider = findSlider();
      expect(tester.getSemantics(slider), isEnabledControl(devices.isNotEmpty));
      final save = buttonOf(find.text('Save'));
      expect(tester.getSemantics(save), isEnabledControl(false),
          reason: 'nothing to save before an edit');

      await tester.tap(slider);
      await tester.pump();
      expect(tester.takeException(), isNull);
      expect(tester.getSemantics(save), isEnabledControl(devices.isNotEmpty),
          reason: 'moving the bitrate slider makes the config savable');
    });
  }

  testWidgets('choosing a framerate shows it and makes the config savable',
      (tester) async {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
    final settings =
        NetworkSettingsController(options: SharedPreferencesAsync())
          ..screenshareConfig = _Config(['gdigrab', 'ddagrab']);
    await pumpPageInShell(
      tester,
      const ScreenshareSettings(constraints: BoxConstraints(maxWidth: 650)),
      providers: [ChangeNotifierProvider.value(value: settings)],
    );
    await tester.pumpAndSettle();
    expect(semanticsLabelled('Framerate (FPS)'), isSemantics(value: '30 FPS'),
        reason: 'a fresh profile defaults to 30 FPS');
    expect(semanticsLabelled('Capture Device'), isSemantics(value: 'gdigrab'));
    final save = buttonOf(find.text('Save'));
    expect(tester.getSemantics(save), isEnabledControl(false));

    await tester.tap(buttonOf(find.text('30 FPS')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('60 FPS').hitTestable());
    await tester.pumpAndSettle();

    expect(semanticsLabelled('Framerate (FPS)'), isSemantics(value: '60 FPS'));
    expect(find.text('120 FPS'), findsNothing, reason: 'the menu closed');
    expect(tester.getSemantics(save), isEnabledControl(true));

    await tester.tap(buttonOf(find.text('gdigrab')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('ddagrab').hitTestable());
    await tester.pumpAndSettle();
    expect(semanticsLabelled('Capture Device'), isSemantics(value: 'ddagrab'));
    expect(semanticsLabelled('Framerate (FPS)'), isSemantics(value: '60 FPS'),
        reason: 'changing the device keeps the chosen framerate');
  });
}
