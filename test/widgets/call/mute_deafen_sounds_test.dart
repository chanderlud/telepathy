import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/audio_settings_controller.dart';
import 'package:telepathy/controllers/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/utils/sound_effects.dart';
import 'package:telepathy/widgets/call/call_controls.dart';

import '../../support/scripted_backend.dart';
import '../../support/test_page.dart';

// Mute and deafen take effect in the state and the backend when pressed,
// before their optional sound has loaded. The tests recreate ux-4 from
// docs/findings/2026-12-18-network-race-audit/flutter-ux.md, and each failure
// message names its finding ID.
//
// The Rust bridge is faked at the `Telepathy` boundary only: the widgets and
// controllers under test are the production ones.

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    outgoingSoundHandle?.cancel();
    otherSoundHandle?.cancel();
    outgoingSoundHandle = null;
    otherSoundHandle = null;
    rootBundle.clear();
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets(
    'ux-4: mute applies to the state and backend before the sound loads',
    (WidgetTester tester) async {
      final RecordingSoundHandle handle = RecordingSoundHandle();
      final RecordingSoundPlayer player = RecordingSoundPlayer(handle);
      final ScriptedTelepathy telepathy = ScriptedTelepathy();
      final StateController stateController = StateController();
      final ProfilesController profilesController =
          await seededProfilesController();
      final AudioSettingsController audio = AudioSettingsController(
        options: SharedPreferencesAsync(),
      );
      await audio.init();
      addTearDown(audio.dispose);

      // The mute sound asset is slow to load; everything else is immediate.
      final Completer<ByteData?> muteAsset = Completer<ByteData?>();
      stubRootBundle(
        (String key) => key == 'assets/sounds/mute.sea'
            ? muteAsset.future
            : emptyAsset(key),
      );

      await pumpPageInShell(
        tester,
        const CallControls(),
        providers: backendProviders(
          state: stateController,
          profiles: profilesController,
          telepathy: telepathy,
          player: player,
          audio: audio,
        ),
        bundle: SvgAwareAssetBundle(emptyAsset),
      );

      await tester.tap(find.bySemanticsLabel('Mute microphone'));
      await pumpFrames(tester);

      expect(
        muteAsset.isCompleted,
        isFalse,
        reason: 'fixture precondition: the mute sound is still loading',
      );
      expect(
        stateController.isMuted,
        isTrue,
        reason: 'ux-4: Mute must take effect when pressed; while the sound '
            'asset loads the microphone stays open and the icon still offers '
            '"Mute microphone", so a second press cancels the first',
      );
      expect(
        telepathy.mutedValues,
        <bool>[true],
        reason: 'ux-4: setMuted(true) must reach the backend before the '
            'optional sound plays',
      );
      expect(
        find.bySemanticsLabel('Unmute microphone'),
        findsOneWidget,
        reason: 'ux-4: the control must reflect the new state at once',
      );

      muteAsset.complete(ByteData(0));
      await pumpFrames(tester);
      expect(
        player.playCalls,
        1,
        reason: 'the mute sound is still best-effort played afterwards',
      );
    },
  );

  testWidgets(
    'ux-4: deafen applies to the state and backend before the sound loads',
    (WidgetTester tester) async {
      final RecordingSoundHandle handle = RecordingSoundHandle();
      final RecordingSoundPlayer player = RecordingSoundPlayer(handle);
      final ScriptedTelepathy telepathy = ScriptedTelepathy();
      final StateController stateController = StateController();
      final ProfilesController profilesController =
          await seededProfilesController();
      final AudioSettingsController audio = AudioSettingsController(
        options: SharedPreferencesAsync(),
      );
      await audio.init();
      addTearDown(audio.dispose);

      final List<String> requestedSounds = [];
      final Completer<ByteData?> deafenAsset = Completer<ByteData?>();
      stubRootBundle((String key) {
        if (key.startsWith('assets/sounds/')) requestedSounds.add(key);
        return key == 'assets/sounds/deafen.sea' ||
                key == 'assets/sounds/undeafen.sea'
            ? deafenAsset.future
            : emptyAsset(key);
      });

      await pumpPageInShell(
        tester,
        const CallControls(),
        providers: backendProviders(
          state: stateController,
          profiles: profilesController,
          telepathy: telepathy,
          player: player,
          audio: audio,
        ),
        bundle: SvgAwareAssetBundle(emptyAsset),
      );

      await tester.tap(find.bySemanticsLabel('Deafen'));
      await pumpFrames(tester);

      expect(
        deafenAsset.isCompleted,
        isFalse,
        reason: 'fixture precondition: the deafen sound is still loading',
      );
      expect(
        stateController.isDeafened,
        isTrue,
        reason: 'ux-4: Deafen must take effect when pressed; while the sound '
            'asset loads the speaker stays open and the control still offers '
            '"Deafen", so a second press cancels the first',
      );
      expect(
          telepathy.mutedValues,
          <bool>[
            true,
          ],
          reason: 'ux-4: deafening must mute the backend at once');
      expect(
        telepathy.deafenedValues,
        <bool>[true],
        reason: 'ux-4: setDeafened(true) must reach the backend before the '
            'optional sound plays',
      );
      expect(
        find.bySemanticsLabel('Undeafen'),
        findsOneWidget,
        reason: 'ux-4: the control must reflect the new state at once',
      );
      expect(requestedSounds, ['assets/sounds/deafen.sea']);

      await tester.tap(find.bySemanticsLabel('Undeafen'));
      await pumpFrames(tester);
      expect(stateController.isDeafened, isFalse);
      expect(telepathy.deafenedValues, <bool>[true, false]);
      expect(telepathy.mutedValues, <bool>[true, false]);
      expect(requestedSounds, [
        'assets/sounds/deafen.sea',
        'assets/sounds/undeafen.sea',
      ]);

      deafenAsset.complete(ByteData(0));
      await pumpFrames(tester);
      expect(player.playCalls, 2);
      expect(
        stateController.isDeafened,
        isFalse,
        reason: 'Late sound playback must leave the latest state in place',
      );
      expect(telepathy.deafenedValues, <bool>[true, false]);
    },
  );
}
