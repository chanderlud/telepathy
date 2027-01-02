import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/room.dart';
import 'package:telepathy/screens/settings/sections/audio/audio_settings.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../../support/platform/microphone_permission.dart';
import '../../../../support/fake_contact.dart';
import 'support/audio_settings_page.dart';

void main() {
  setUp(() {
    FakeMicrophonePermission().install();
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets('fits a phone at twice the text size',
      (WidgetTester tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 2.0;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final telepathy = FakeTelepathy();

    // A Pixel 7 is 412 px wide, and the settings page keeps 20 px on each side.
    await pumpAudioSettings(
      tester,
      FakeAudioDevices(telepathy: telepathy),
      FakeAudioSettingsController(),
      width: 372,
      size: const Size(412, 915),
    );

    expect(tester.takeException(), isNull);
    final Rect page = tester.getRect(find.byType(AudioSettings));
    for (final String label in <String>['Sound Test', 'Vanilla']) {
      final Rect text = tester.getRect(find.text(label));
      expect(text.left, greaterThanOrEqualTo(page.left), reason: label);
      expect(text.right, lessThanOrEqualTo(page.right), reason: label);
    }
    final RenderParagraph soundTest =
        tester.renderObject<RenderParagraph>(find.text('Sound Test'));
    expect(
        soundTest.size.height,
        greaterThanOrEqualTo(
            soundTest.getMaxIntrinsicHeight(soundTest.size.width) - 0.01),
        reason: 'the label is cut off below its first line');
  });

  testWidgets('labelled switches and sliders drive settings during a call',
      (WidgetTester tester) async {
    final telepathy = FakeTelepathy();
    final audioSettingsController = FakeAudioSettingsController();
    final preferencesController = FakePreferencesController();
    final networkSettingsController = FakeNetworkSettingsController();
    final player = FakeSoundPlayer();
    final state = StateController()
      ..setAcceptedCall(FakeContact(id: 'riley', contactNickname: 'Riley'), 2)
      ..promotePendingCall();
    await pumpAudioSettings(
      tester,
      FakeAudioDevices(telepathy: telepathy),
      audioSettingsController,
      preferencesController: preferencesController,
      networkSettingsController: networkSettingsController,
      player: player,
      stateController: state,
    );

    // Efficiency mode: the switch is named after its row and reports its
    // toggled state.
    final efficiency = toggleLabelled('Enable Efficiency Mode');
    expect(
      tester.getSemantics(efficiency),
      isSemantics(
        label: 'Enable Efficiency Mode',
        hasToggledState: true,
        isToggled: false,
        hasEnabledState: true,
        isEnabled: true,
      ),
    );
    await tester.ensureVisible(efficiency);
    await tester.pumpAndSettle();
    await tester.tap(efficiency);
    await tester.pumpAndSettle();
    expect(preferencesController.efficiencyMode, isTrue);
    expect(telepathy.efficiencyModeCalls, <bool>[true]);
    expect(
      tester.getSemantics(efficiency),
      isSemantics(
        label: 'Enable Efficiency Mode',
        hasToggledState: true,
        isToggled: true,
        hasEnabledState: true,
        isEnabled: true,
      ),
    );

    // Sound effect volume spans -20..20 dB; its current value is announced
    // with the dB label, and tapping the middle of the track sets 0 dB.
    final volume = sliderLabelled('Sound Effect Volume');
    await tester.ensureVisible(volume);
    await tester.pumpAndSettle();
    expect(tester.getSemantics(volume),
        isSemantics(label: 'Sound Effect Volume', value: '-10.00 db'));
    await tester.tap(volume);
    await tester.pumpAndSettle();
    expect(audioSettingsController.soundVolume, closeTo(0, 0.5));
    expect(player.volumes.single, audioSettingsController.soundVolume);

    // Residual bits spans 2..8 bits: three quarters along the track is 6.5.
    final residualBits = sliderLabelled('Residual Bits');
    await tester.ensureVisible(residualBits);
    await tester.pumpAndSettle();
    final Rect track = tester.getRect(residualBits);
    await tester
        .tapAt(Offset(track.left + track.width * 0.75, track.center.dy));
    await tester.pumpAndSettle();
    expect(networkSettingsController.codecConfig.residualBits, 6.5);
    expect(
        find.descendant(
          of: find.widgetWithText(Row, 'Residual Bits'),
          matching: find.text('6.5'),
        ),
        findsOneWidget);
    expect(tester.getSemantics(residualBits),
        isSemantics(label: 'Residual Bits', value: '6.5'));

    final vbr = toggleLabelled('Variable Bitrate (VBR)');
    await tester.ensureVisible(vbr);
    await tester.pumpAndSettle();
    await tester.tap(vbr);
    await tester.pumpAndSettle();
    expect(networkSettingsController.codecConfig.vbr, isFalse);

    // Turning the codec off hides its dependent controls.
    final enableCodec = toggleLabelled('Enable Codec');
    await tester.ensureVisible(enableCodec);
    await tester.pumpAndSettle();
    await tester.tap(enableCodec);
    await tester.pumpAndSettle();
    expect(networkSettingsController.codecConfig.enabled, isFalse);
    expect(telepathy.codecConfigs.last, networkSettingsController.codecConfig);
    expect(state.hasLiveCall, isTrue);
    expect(toggleLabelled('Variable Bitrate (VBR)'), findsNothing);
    expect(sliderLabelled('Residual Bits'), findsNothing);
  });

  testWidgets('dragging residual bits renegotiates once on release',
      (WidgetTester tester) async {
    final telepathy = FakeTelepathy();
    final network = FakeNetworkSettingsController();
    await pumpAudioSettings(
      tester,
      FakeAudioDevices(telepathy: telepathy),
      FakeAudioSettingsController(),
      networkSettingsController: network,
    );
    final slider = sliderLabelled('Residual Bits');
    await tester.ensureVisible(slider);
    await tester.pumpAndSettle();
    final track = tester.getRect(slider);
    final gesture = await tester.startGesture(track.center);
    await gesture.moveBy(Offset(track.width * 0.15, 0));
    await tester.pump();
    await gesture.moveTo(track.centerRight - const Offset(1, 0));
    await tester.pump();
    expect(find.text('8.0'), findsWidgets);
    expect(telepathy.codecConfigs, isEmpty);
    await gesture.up();
    await tester.pumpAndSettle();
    expect(telepathy.codecConfigs.single.residualBits, 8);
    expect(await SharedPreferencesAsync().getDouble('codecResidualBits'), 8);
  });

  testWidgets('a room explains its fixed codec format',
      (WidgetTester tester) async {
    final telepathy = FakeTelepathy();
    final state = StateController()
      ..setPendingRoom(Room(id: 'music', peerIds: [], nickname: 'Music'))
      ..promotePendingCall();
    final network = FakeNetworkSettingsController();
    await pumpAudioSettings(tester, FakeAudioDevices(telepathy: telepathy),
        FakeAudioSettingsController(),
        stateController: state, networkSettingsController: network);

    expect(find.textContaining('Room calls use a fixed compression format'),
        findsOneWidget);
    final codec = toggleLabelled('Enable Codec');
    await tester.ensureVisible(codec);
    await tester.pumpAndSettle();
    await tester.tap(codec);
    await tester.pumpAndSettle();

    expect(telepathy.codecConfigs.single.enabled, isFalse);
    expect(state.activeRoom?.nickname, 'Music');
  });

  testWidgets('sliders end at the limits of what they set',
      (WidgetTester tester) async {
    final settings = FakeAudioSettingsController();
    final network = FakeNetworkSettingsController();
    await pumpAudioSettings(
      tester,
      FakeAudioDevices(telepathy: FakeTelepathy()),
      settings,
      networkSettingsController: network,
    );
    Future<void> slideToEnds(String label) async {
      final Finder slider = sliderLabelled(label);
      await tester.ensureVisible(slider);
      await tester.pumpAndSettle();
      final Rect box = tester.getRect(slider);
      await tester.tapAt(box.centerRight - const Offset(0.1, 0));
      await tester.pumpAndSettle();
    }

    await slideToEnds('Sound Effect Volume');
    expect(settings.soundVolume, closeTo(20, 0.1));
    await tester.tapAt(
        tester.getRect(sliderLabelled('Sound Effect Volume')).centerLeft);
    await tester.pumpAndSettle();
    expect(settings.soundVolume, closeTo(-20, 0.1));

    // A value stored by another version is shown at the nearest end.
    for (final (double stored, double shown) in <(double, double)>[
      (1, 2),
      (9, 8),
    ]) {
      network.codecConfig = CodecConfig(
          enabled: true, vbr: true, residualBits: stored, vbrEffort: 0);
      await tester.pumpWidget(const SizedBox());
      await pumpAudioSettings(
        tester,
        FakeAudioDevices(telepathy: FakeTelepathy()),
        settings,
        networkSettingsController: network,
      );
      expect(
          tester
              .widgetList<TpSlider>(find.byType(TpSlider))
              .map((TpSlider slider) => slider.value),
          contains(shown));
    }
  });

  testWidgets('stored codec bits show as what the backend receives',
      (WidgetTester tester) async {
    for (final (double stored, double used) in <(double, double)>[
      (double.nan, 2),
      (0, 2),
      (99, 8),
    ]) {
      await SharedPreferencesAsync().setDouble('codecResidualBits', stored);
      final network = FakeNetworkSettingsController();
      network.codecConfig = await network.loadCodecConfig();
      final telepathy = FakeTelepathy();
      await pumpAudioSettings(tester, FakeAudioDevices(telepathy: telepathy),
          FakeAudioSettingsController(),
          networkSettingsController: network);

      final Finder vbr = toggleLabelled('Variable Bitrate (VBR)');
      final TpSlider bits = tester
          .widgetList<TpSlider>(find.byType(TpSlider))
          .singleWhere((TpSlider slider) => slider.max == 8);
      expect(bits.value, used);
      await tester.ensureVisible(vbr);
      await tester.pumpAndSettle();
      await tester.tap(vbr);
      await tester.pumpAndSettle();
      expect(telepathy.codecConfigs.single.residualBits, used,
          reason: 'stored $stored');
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('the custom ringtone switch reaches the backend and is kept',
      (WidgetTester tester) async {
    final telepathy = FakeTelepathy();
    final preferences = FakePreferencesController();
    await pumpAudioSettings(
      tester,
      FakeAudioDevices(telepathy: telepathy),
      FakeAudioSettingsController(),
      preferencesController: preferences,
    );

    final Finder toggle = toggleLabelled('Play Custom Ringtones');
    await tester.ensureVisible(toggle);
    await tester.pumpAndSettle();
    await tester.tap(toggle);
    await tester.pumpAndSettle();

    expect(telepathy.playCustomRingtoneCalls, <bool>[false]);
    expect(preferences.playCustomRingtones, isFalse);
    expect(tester.getSemantics(toggle), isSemantics(isToggled: false));
  });

  testWidgets('VBR effort starts off and saves the recommended level',
      (WidgetTester tester) async {
    final telepathy = FakeTelepathy();
    final network = FakeNetworkSettingsController();
    await pumpAudioSettings(
      tester,
      FakeAudioDevices(telepathy: telepathy),
      FakeAudioSettingsController(),
      networkSettingsController: network,
    );

    expect(find.text('VBR Effort'), findsOneWidget);
    expect(_vbrEffortLabel(tester), 'Off');

    final slider = tester.widget<TpSlider>(_vbrEffortSlider);
    expect(slider.value, 0);
    expect(slider.max, 6);
    expect(slider.divisions, 6);

    slider.onChanged!(1);
    slider.onChanged!(2);
    await tester.pump();
    expect(_vbrEffortLabel(tester), '2 (Recommended)');
    expect(network.codecConfig.vbrEffort, 0);
    expect(telepathy.codecConfigs, isEmpty);
    slider.onChangeEnd!(2);
    await tester.pumpAndSettle();

    expect(network.codecConfig.vbrEffort, 2);
    expect(telepathy.codecConfigs.single.vbrEffort, 2);
    expect(_vbrEffortLabel(tester), '2 (Recommended)');
    expect(tester.widget<TpSlider>(_vbrEffortSlider).value, 2);
    expect(await SharedPreferencesAsync().getInt('codecVbrEffort'), 2);

    tester.widget<TpSlider>(_vbrEffortSlider)
      ..onChanged!(5)
      ..onChangeEnd!(5);
    await tester.pumpAndSettle();

    expect(_vbrEffortLabel(tester), '5');
    expect(await SharedPreferencesAsync().getInt('codecVbrEffort'), 5);
  });

  testWidgets('VBR effort can be slid to its highest level and back to Off',
      (WidgetTester tester) async {
    await pumpAudioSettings(
      tester,
      FakeAudioDevices(telepathy: FakeTelepathy()),
      FakeAudioSettingsController(),
      networkSettingsController: FakeNetworkSettingsController(),
    );
    await tester.ensureVisible(_vbrEffortSlider);
    await tester.pumpAndSettle();
    final Rect slider = tester.getRect(_vbrEffortSlider);

    await tester.tapAt(slider.centerRight - const Offset(1, 0));
    await tester.pumpAndSettle();
    expect(_vbrEffortLabel(tester), '6');
    await tester.tapAt(slider.centerLeft + const Offset(1, 0));
    await tester.pumpAndSettle();
    expect(_vbrEffortLabel(tester), 'Off');
  });

  testWidgets('VBR effort is clamped to the supported range',
      (WidgetTester tester) async {
    final network = FakeNetworkSettingsController();
    await pumpAudioSettings(
      tester,
      FakeAudioDevices(telepathy: FakeTelepathy()),
      FakeAudioSettingsController(),
      networkSettingsController: network,
    );

    await network.updateCodec(vbrEffort: 40);
    await tester.pumpAndSettle();
    expect(network.codecConfig.vbrEffort, 6);
    expect(tester.widget<TpSlider>(_vbrEffortSlider).value, 6);
    expect(await SharedPreferencesAsync().getInt('codecVbrEffort'), 6);

    await network.updateCodec(vbrEffort: -3);
    await tester.pumpAndSettle();
    expect(network.codecConfig.vbrEffort, 0);
    expect(_vbrEffortLabel(tester), 'Off');
  });

  testWidgets('VBR effort is hidden while VBR is off',
      (WidgetTester tester) async {
    final network = FakeNetworkSettingsController();
    await pumpAudioSettings(
      tester,
      FakeAudioDevices(telepathy: FakeTelepathy()),
      FakeAudioSettingsController(),
      networkSettingsController: network,
    );
    expect(find.text('VBR Effort'), findsOneWidget);

    await network.updateCodec(vbr: false);
    await tester.pumpAndSettle();

    expect(find.text('VBR Effort'), findsNothing);
    expect(_vbrEffortSlider, findsNothing);
    expect(find.text('Residual Bits'), findsOneWidget);
  });
}

final Finder _vbrEffortSlider = find.byWidgetPredicate(
  (widget) => widget is TpSlider && widget.semanticLabel == 'VBR Effort',
  description: 'VBR effort slider',
);

/// The value shown at the end of the "VBR Effort" row.
String? _vbrEffortLabel(WidgetTester tester) => tester
    .widgetList<Text>(find.descendant(
      of: find.widgetWithText(Row, 'VBR Effort').last,
      matching: find.byType(Text),
    ))
    .last
    .data;
