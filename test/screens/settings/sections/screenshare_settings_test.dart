// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/network_settings_controller.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/screens/settings/sections/screenshare_settings.dart';
import 'package:telepathy/widgets/common/index.dart';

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
      await tester.pumpWidget(ChangeNotifierProvider.value(
        value: settings,
        child: const MaterialApp(
            home: Scaffold(
                body: ScreenshareSettings(
          constraints: BoxConstraints(maxWidth: 650),
        ))),
      ));
      await tester.pumpAndSettle();
      final menus = tester
          .widgetList<DropdownMenu<String>>(find.byType(DropdownMenu<String>));
      expect(menus.length, 3);
      expect(menus.every((menu) => menu.enabled == devices.isNotEmpty), isTrue);
      final slider = tester.widget<Slider>(find.byType(Slider));
      expect(slider.onChanged != null, devices.isNotEmpty);
      await tester.tap(find.byType(Slider));
      await tester.pump();
      expect(tester.takeException(), isNull);
      expect(
          tester.widget<Button>(find.byType(Button)).disabled, devices.isEmpty);
    });
  }
}
