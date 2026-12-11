import 'dart:convert';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/screens/settings/view.dart';

import 'support/golden_app.dart';

/// Settings goldens: every section, reached through the gear button and the
/// section menu, plus the open device dropdown and the overlay color picker.
void main() {
  goldenTest('settings, general', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await openSettings(tester);
    expect(find.text('Primary Color'), findsOneWidget);
    await expectGolden(tester, 'settings_general');
  });

  goldenTest('settings, audio and video', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await openSettings(tester);
    await tester.tap(find.text('Audio & Video'));
    await settle(tester);
    expect(find.text('Audio Options'), findsOneWidget);
    await expectGolden(tester, 'settings_audio_video');
  });

  goldenTest('settings, audio and video, input device dropdown open',
      (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await openSettings(tester);
    await tester.tap(find.text('Audio & Video'));
    await settle(tester);
    await tester.tap(svgAsset('DropdownDown.svg').first);
    await settle(tester, steps: 4);
    expect(find.text('Blue Yeti Stereo Microphone'), findsWidgets);
    await expectGolden(tester, 'settings_audio_video_dropdown_open');
  });

  goldenTest('settings, audio and video, disconnected output device',
      (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    // Headphones chosen in an earlier session and since unplugged.
    await app.audioSettings.updateOutputDevice('bluez_output.sony-wh1000xm5',
        name: 'Sony WH-1000XM5');
    await app.pump(tester);
    await openSettings(tester);
    await tester.tap(find.text('Audio & Video'));
    await settle(tester);
    await tester.tap(svgAsset('DropdownDown.svg').at(1));
    await settle(tester, steps: 4);
    expect(find.text('Selected output device is unavailable'), findsOneWidget);
    expect(find.text('Sony WH-1000XM5'), findsNWidgets(2));
    await expectGolden(
        tester, 'settings_audio_video_disconnected_output_device');
  });

  goldenTest('settings, profiles', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    // Two more saved identities, stored the way the controller persists
    // them, so the list shows alternating rows and inactive profiles.
    const FlutterSecureStorage storage = FlutterSecureStorage();
    final List<String> ids = <String>['mock-profile'];
    for (final (String id, String nickname, String peerId) in const [
      ('work-laptop', 'Work Laptop', 'mock-peer-work'),
      ('zoe-desktop', 'Zoë’s Desktop', 'mock-peer-zoe'),
    ]) {
      await storage.write(
          key: '$id-keypair',
          value: base64Encode(List<int>.generate(32, (int i) => 255 - i)));
      await storage.write(key: '$id-peerId', value: peerId);
      await storage.write(key: '$id-nickname', value: nickname);
      await storage.write(key: '$id-contacts', value: '{}');
      await storage.write(key: '$id-rooms', value: '{}');
      ids.add(id);
    }
    await app.options.setStringList('profilesV2', ids);
    await app.profiles.init(const <String>[]);
    await app.pump(tester);
    await openSettings(tester);
    await tester.tap(find.text('Profiles'));
    await settle(tester);
    expect(find.text('Mock User'), findsOneWidget);
    expect(find.text('Zoë’s Desktop'), findsOneWidget);
    expect(find.text('Set Active'), findsNWidgets(2));
    await expectGolden(tester, 'settings_profiles');
  });

  goldenTest('settings, networking', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await openSettings(tester);
    await tester.tap(find.text('Networking'));
    await settle(tester);
    expect(find.text('Use Custom Relays'), findsOneWidget);
    await expectGolden(tester, 'settings_networking');
  });

  goldenTest('settings, log viewer', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await openSettings(tester);
    // The log view prints wall-clock timestamps, so replace whatever the
    // boot logged with a fixed session excerpt.
    console.logs = <Log>[
      Log('Session manager started', 'info', DateTime(2026, 12, 6, 9, 41, 7)),
      Log('Connected to mock-peer-ada via 192.168.1.42:4160', 'info',
          DateTime(2026, 12, 6, 9, 41, 9, 312)),
      Log('Relay usw1-1.relay.iroh.network selected for mock-peer-grace',
          'debug', DateTime(2026, 12, 6, 9, 41, 10, 48)),
      Log('Session with mock-peer-margaret ended: peer went offline', 'warning',
          DateTime(2026, 12, 6, 9, 52, 33, 905)),
      Log('Failed to open output device "HDMI / DisplayPort 2": busy', 'error',
          DateTime(2026, 12, 6, 9, 53, 1, 17)),
    ];
    addTearDown(() => console.logs = <Log>[]);
    await tester.tap(find.text('View Log'));
    await settle(tester);
    expect(find.textContaining('Session manager started'), findsOneWidget);
    await expectGolden(tester, 'settings_logs');
  });

  goldenTest('settings, overlay', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await openSettings(tester);
    await _showOverlaySection(tester);
    expect(find.text('Background Color'), findsOneWidget);
    await expectGolden(tester, 'settings_overlay');
  });

  goldenTest('settings, overlay color picker dialog',
      (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await openSettings(tester);
    await _showOverlaySection(tester);
    await tester.tap(find.text('Change').first);
    await settle(tester);
    expect(find.text('Pick a color'), findsOneWidget);
    await expectGolden(tester, 'settings_overlay_color_picker');
  });

  goldenTest('settings, narrow window with the section menu open',
      (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester, size: narrowCanvas);
    await openSettings(tester);
    await tester.tap(svgAsset('HamburgerClosed.svg'));
    await settle(tester);
    expect(find.text('Networking'), findsOneWidget);
    await expectGolden(tester, 'settings_narrow_menu_open');
  });
}

/// The overlay section is listed in the menu only on Windows hosts, so the
/// golden selects it through the page's own section handler.
Future<void> _showOverlaySection(WidgetTester tester) async {
  final SettingsPageState page =
      tester.state<SettingsPageState>(find.byType(SettingsPage));
  await page.tapHandler(SettingsSection.overlay);
  await settle(tester);
}
