import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/audio_settings_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/call/call_controls.dart';

import '../../support/control_finders.dart';
import '../../support/fake_contact.dart';
import '../../support/test_page.dart';
import '../home/support/layout_harness.dart' show FakeSoundPlayer;

class _OpaqueTelepathy implements Telepathy {
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// Records the audio settings the controls push to the backend.
class _RecordingTelepathy implements Telepathy {
  final List<bool> muted = [];
  final List<bool> deafened = [];
  final List<double> outputVolumes = [];
  final List<double> inputVolumes = [];
  final List<double> rmsThresholds = [];

  @override
  void setMuted({required bool muted}) => this.muted.add(muted);

  @override
  void setDeafened({required bool deafened}) => this.deafened.add(deafened);

  @override
  void setOutputVolume({required double decibel}) => outputVolumes.add(decibel);

  @override
  void setInputVolume({required double decibel}) => inputVolumes.add(decibel);

  @override
  void setRmsThreshold({required double decimal}) => rmsThresholds.add(decimal);

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _OpaquePlayer implements SoundPlayer {
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

VideoSessionIdentity _identity() => VideoSessionIdentity(
      peerId: 'desktop-peer',
      sessionId: VideoSessionId(
        field0: U8Array16(Uint8List.fromList(List<int>.filled(16, 1))),
      ),
    );

VideoCapabilities _capabilities({required bool available}) => VideoCapabilities(
      send: available
          ? const VideoCapabilityAvailability.available()
          : const VideoCapabilityAvailability.unavailable(
              VideoUnavailable.runtimeUnavailable(),
            ),
      receive: const VideoCapabilityAvailability.available(),
      sendSources: available
          ? const [
              VideoSourceCapability(source: VideoSource.display, formats: [])
            ]
          : const [],
      receiveFormats: const [],
    );

Future<AudioSettingsController> _pumpControls(
  WidgetTester tester, {
  required StateController state,
  VideoControlActions? actions,
  Telepathy? telepathy,
  SoundPlayer? player,
}) async {
  final audio = AudioSettingsController(options: SharedPreferencesAsync());
  await audio.init();
  addTearDown(audio.dispose);
  await pumpPageInShell(
    tester,
    CallControls(videoActions: actions),
    providers: [
      ChangeNotifierProvider.value(value: state),
      ChangeNotifierProvider.value(value: audio),
      Provider<Telepathy>.value(value: telepathy ?? _OpaqueTelepathy()),
      Provider<SoundPlayer>.value(value: player ?? _OpaquePlayer()),
    ],
  );
  return audio;
}

/// The slider whose accessible name is [label].
Finder _slider(String label) => find.byWidgetPredicate(
    (widget) => widget is TpSlider && widget.semanticLabel == label,
    description: 'TpSlider "$label"');

/// Every screenshare error is shown through one dialog titled
/// 'Screenshare Unavailable'. Checks both its visible title and the route
/// stack, so the assertion keeps failing if any dialog route is pushed,
/// whatever widget renders it.
void _expectNoDialog(WidgetTester tester) {
  expect(find.text('Screenshare Unavailable'), findsNothing,
      reason: 'no screenshare error may be shown');
  expect(tester.state<NavigatorState>(find.byType(Navigator)).canPop(), isFalse,
      reason: 'no dialog route may be pushed over the controls');
}

void _publish(
        StateController state, VideoSessionIdentity identity, VideoPhase phase,
        {VideoTerminalReason? reason}) =>
    state.videoLifecycle(VideoLifecycleEvent(
      identity: identity,
      role: VideoRole.sender,
      source: VideoSource.display,
      phase: phase,
      terminalReason: reason,
    ));

final _shareButton = buttonOf(find.bySemanticsLabel('Screenshare icon'));

void _callDesktop(StateController state) {
  state
    ..setPendingContact(
      FakeContact(id: 'desktop-peer', contactNickname: 'Desktop'),
    )
    ..promotePendingCall();
}

void main() {
  setUp(() {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets('mute button toggles the microphone and names its next action',
      (tester) async {
    final state = StateController();
    final telepathy = _RecordingTelepathy();
    await _pumpControls(tester,
        state: state, telepathy: telepathy, player: FakeSoundPlayer());

    expect(find.bySemanticsLabel('Mute microphone'), findsOneWidget);
    expect(svgIcon('Microphone'), findsOneWidget);

    await tester.tap(find.bySemanticsLabel('Mute microphone'));
    await tester.pumpAndSettle();
    expect(state.isMuted, isTrue);
    expect(telepathy.muted, [true]);
    expect(find.bySemanticsLabel('Unmute microphone'), findsOneWidget);
    expect(svgIcon('MicrophoneOff'), findsOneWidget);

    // Keyboard activation reaches the same action.
    Focus.of(tester.element(svgIcon('MicrophoneOff'))).requestFocus();
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(state.isMuted, isFalse);
    expect(telepathy.muted, [true, false]);
    expect(find.bySemanticsLabel('Mute microphone'), findsOneWidget);
  });

  testWidgets('mute button does nothing while deafened', (tester) async {
    final state = StateController()..deafen();
    final telepathy = _RecordingTelepathy();
    await _pumpControls(tester,
        state: state, telepathy: telepathy, player: FakeSoundPlayer());

    expect(find.bySemanticsLabel('Unmute microphone'), findsOneWidget);
    await tester.tap(find.bySemanticsLabel('Unmute microphone'));
    await tester.pumpAndSettle();
    expect(state.isMuted, isTrue, reason: 'deafening keeps the mic muted');
    expect(telepathy.muted, isEmpty);
  });

  testWidgets('deafen button toggles output and names its next action',
      (tester) async {
    final state = StateController();
    final telepathy = _RecordingTelepathy();
    await _pumpControls(tester,
        state: state, telepathy: telepathy, player: FakeSoundPlayer());

    await tester.tap(find.bySemanticsLabel('Deafen'));
    await tester.pumpAndSettle();
    expect(state.isDeafened, isTrue);
    expect(telepathy.deafened, [true]);
    expect(telepathy.muted, [true]);
    expect(find.bySemanticsLabel('Undeafen'), findsOneWidget);
    expect(svgIcon('SpeakerOff'), findsOneWidget);

    await tester.tap(find.bySemanticsLabel('Undeafen'));
    await tester.pumpAndSettle();
    expect(state.isDeafened, isFalse);
    expect(telepathy.deafened, [true, false]);
    expect(telepathy.muted, [true, false]);
    expect(find.bySemanticsLabel('Deafen'), findsOneWidget);
  });

  testWidgets('settings and screenshare buttons have accessible names',
      (tester) async {
    final state = StateController();
    await _pumpControls(tester, state: state);

    expect(
        tester.getSemantics(buttonOf(svgIcon('Settings'))),
        isSemantics(
            label: 'Settings',
            isButton: true,
            hasEnabledState: true,
            isEnabled: true));
    // No direct call yet, so screen sharing is unavailable.
    expect(
        tester.getSemantics(_shareButton),
        isSemantics(
            label: 'Share screen',
            isButton: true,
            hasEnabledState: true,
            isEnabled: false));
  });

  testWidgets('sliders set the volumes and sensitivity they are named for',
      (tester) async {
    final state = StateController();
    final telepathy = _RecordingTelepathy();
    final audio = await _pumpControls(tester,
        state: state, telepathy: telepathy, player: FakeSoundPlayer());

    expect(find.byType(TpSlider), findsNWidgets(3));
    expect(findSlider(), findsNWidgets(3));

    Future<void> tapAt(String label, double fraction) async {
      final Rect rect = tester.getRect(_slider(label));
      await tester
          .tapAt(Offset(rect.left + rect.width * fraction, rect.center.dy));
      await tester.pumpAndSettle();
    }

    await tapAt('Output Volume', 0.75);
    expect(audio.outputVolume, closeTo(7.5, 0.001));
    expect(telepathy.outputVolumes.single, closeTo(7.5, 0.001));

    await tapAt('Input Volume', 0.25);
    expect(audio.inputVolume, closeTo(-7.5, 0.001));
    expect(telepathy.inputVolumes.single, closeTo(-7.5, 0.001));

    // Sensitivity runs from -16 to 50 dB.
    await tapAt('Input Sensitivity', 0.5);
    expect(audio.inputSensitivity, closeTo(17, 0.001));
    expect(telepathy.rmsThresholds.single, closeTo(17, 0.001));

    // The values stay inside the slider bounds at the very ends.
    await tapAt('Output Volume', 0);
    expect(audio.outputVolume, -15);
    expect(telepathy.outputVolumes.last, -15);
  });

  testWidgets('desktop control requests display and stops the local share',
      (tester) async {
    final state = StateController();
    _callDesktop(state);
    final identity = _identity();
    var requestCalls = 0;
    final stopped = <VideoSessionIdentity>[];
    await _pumpControls(tester,
        state: state,
        actions: VideoControlActions(
          videoCapabilities: () async => _capabilities(available: true),
          isSourceConfigured: (_) async => true,
          requestDisplay: (_) async {
            requestCalls += 1;
            return VideoStartOutcome.requested(identity);
          },
          stop: (value) async {
            stopped.add(value);
            return VideoStopOutcome.stopped;
          },
        ));

    await tester.tap(_shareButton);
    await tester.pump();
    expect(requestCalls, 1);
    _publish(state, identity, VideoPhase.offering);
    await tester.pump();
    expect(state.isSendingScreenshare, isTrue,
        reason: 'a pending offer can already be cancelled');

    await tester.tap(_shareButton);
    await tester.pump();
    expect(stopped, [identity]);
    _publish(state, identity, VideoPhase.terminal,
        reason: VideoTerminalReason.stopped);
    await tester.pump();
    expect(state.isSendingScreenshare, isFalse);
    _expectNoDialog(tester);
  });

  testWidgets('explains a share the peer rejects after the request',
      (tester) async {
    final state = StateController();
    _callDesktop(state);
    await _pumpControls(tester,
        state: state,
        actions: VideoControlActions(
          videoCapabilities: () async => _capabilities(available: true),
          isSourceConfigured: (_) async => true,
          requestDisplay: (_) async => VideoStartOutcome.requested(_identity()),
          stop: (_) async => VideoStopOutcome.stopped,
        ));

    _publish(state, _identity(), VideoPhase.offering);
    _publish(state, _identity(), VideoPhase.terminal,
        reason: VideoTerminalReason.rejected);
    await tester.pumpAndSettle();

    expect(find.text('Your contact could not accept the screen share.'),
        findsOneWidget);
    expect(state.isSendingScreenshare, isFalse);
  });

  testWidgets('unavailable generic start preserves the existing message',
      (tester) async {
    final state = StateController();
    state
      ..setPendingContact(
        FakeContact(id: 'desktop-peer', contactNickname: 'Desktop'),
      )
      ..promotePendingCall();
    final actions = VideoControlActions(
      videoCapabilities: () async => _capabilities(available: true),
      isSourceConfigured: (_) async => true,
      requestDisplay: (_) async => const VideoStartOutcome.unavailable(
        VideoUnavailable.runtimeUnavailable(),
      ),
      stop: (_) async => VideoStopOutcome.stopped,
    );

    await _pumpControls(tester, state: state, actions: actions);
    await tester.tap(_shareButton);
    await tester.pumpAndSettle();

    expect(find.text('Screenshare Unavailable'), findsOneWidget);
    expect(state.isSendingScreenshare, isFalse);
  });

  testWidgets(
      'two stop clicks stop the captured identity once without preflight',
      (tester) async {
    final state = StateController();
    _callDesktop(state);
    final identity = _identity();
    _publish(state, identity, VideoPhase.active);
    final stopping = Completer<VideoStopOutcome>();
    final stopped = <VideoSessionIdentity>[];
    var probes = 0;
    var starts = 0;
    await _pumpControls(tester,
        state: state,
        actions: VideoControlActions(
          videoCapabilities: () async {
            probes++;
            return _capabilities(available: false);
          },
          isSourceConfigured: (_) async => false,
          requestDisplay: (_) async {
            starts++;
            return VideoStartOutcome.requested(identity);
          },
          stop: (id) {
            stopped.add(id);
            return stopping.future;
          },
        ));
    // Two clicks land before the controls rebuild.
    await tester.tap(_shareButton);
    await tester.tap(_shareButton);
    await tester.pump();
    expect(probes, 0);
    expect(stopped, [identity]);
    expect(starts, 0);
    stopping.complete(VideoStopOutcome.notFound);
    await tester.pumpAndSettle();
    _expectNoDialog(tester);
  });

  testWidgets(
      'a start click cannot become a stop while its capability probe is pending',
      (tester) async {
    final state = StateController();
    _callDesktop(state);
    final capabilities = Completer<VideoCapabilities>();
    var starts = 0;
    var stops = 0;
    await _pumpControls(tester,
        state: state,
        actions: VideoControlActions(
          videoCapabilities: () => capabilities.future,
          isSourceConfigured: (_) async => true,
          requestDisplay: (_) async {
            starts++;
            return VideoStartOutcome.requested(_identity());
          },
          stop: (_) async {
            stops++;
            return VideoStopOutcome.stopped;
          },
        ));
    await tester.tap(_shareButton);
    _publish(state, _identity(), VideoPhase.active);
    capabilities.complete(_capabilities(available: true));
    await tester.pump();
    expect(starts, 0);
    expect(stops, 0);
    expect(state.isSendingScreenshare, isTrue);
  });

  for (final redial in [false, true]) {
    testWidgets(
        'configuration check cannot start sharing after hangup (redial=$redial)',
        (tester) async {
      final state = StateController();
      _callDesktop(state);
      final configured = Completer<bool>();
      var checks = 0;
      var starts = 0;
      await _pumpControls(tester,
          state: state,
          actions: VideoControlActions(
            videoCapabilities: () async => _capabilities(available: true),
            isSourceConfigured: (_) {
              checks++;
              return configured.future;
            },
            requestDisplay: (_) async {
              starts++;
              return VideoStartOutcome.requested(_identity());
            },
            stop: (_) async => VideoStopOutcome.stopped,
          ));
      // Two clicks land before the controls rebuild.
      await tester.tap(_shareButton);
      await tester.tap(_shareButton);
      await tester.pump();
      state.endOfCall();
      if (redial) _callDesktop(state);
      configured.complete(true);
      await tester.pump(const Duration(seconds: 1));
      expect(checks, 1);
      expect(starts, 0);
      expect(tester.takeException(), isNull);
    });
  }

  testWidgets(
      'a delayed start outcome cannot show an error in a new call to the same peer',
      (tester) async {
    final state = StateController();
    _callDesktop(state);
    final response = Completer<VideoStartOutcome>();
    var requests = 0;
    await _pumpControls(tester,
        state: state,
        actions: VideoControlActions(
          videoCapabilities: () async => _capabilities(available: true),
          isSourceConfigured: (_) async => true,
          requestDisplay: (_) {
            requests++;
            return response.future;
          },
          stop: (_) async => VideoStopOutcome.stopped,
        ));
    await tester.tap(_shareButton);
    await tester.pump();
    expect(requests, 1);
    state.endOfCall();
    _callDesktop(state);
    response.complete(const VideoStartOutcome.unavailable(
        VideoUnavailable.runtimeUnavailable()));
    await tester.pumpAndSettle();
    _expectNoDialog(tester);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('a late Requested result after redial leaves the new call idle',
      (tester) async {
    final state = StateController();
    _callDesktop(state);
    final response = Completer<VideoStartOutcome>();
    await _pumpControls(tester,
        state: state,
        actions: VideoControlActions(
          videoCapabilities: () async => _capabilities(available: true),
          isSourceConfigured: (_) async => true,
          requestDisplay: (_) => response.future,
          stop: (_) async => VideoStopOutcome.stopped,
        ));
    await tester.tap(_shareButton);
    await tester.pump();
    state.endOfCall();
    _callDesktop(state);
    response.complete(VideoStartOutcome.requested(_identity()));
    await tester.pumpAndSettle();
    expect(state.isSendingScreenshare, isFalse);
    _expectNoDialog(tester);
    await tester.pump(const Duration(seconds: 1));
  });

  for (final (outcome, message) in [
    (
      const VideoStartOutcome.noSession(),
      'The direct call is no longer available.'
    ),
    (
      const VideoStartOutcome.alreadyActive(),
      'A screen share is already in progress.'
    ),
    (
      const VideoStartOutcome.failed(VideoTerminalReason.rejected),
      'Your contact could not accept the screen share.'
    ),
  ]) {
    testWidgets('explains ${outcome.runtimeType} for the current call',
        (tester) async {
      final state = StateController();
      _callDesktop(state);
      await _pumpControls(tester,
          state: state,
          actions: VideoControlActions(
            videoCapabilities: () async => _capabilities(available: true),
            isSourceConfigured: (_) async => true,
            requestDisplay: (_) async => outcome,
            stop: (_) async => VideoStopOutcome.notFound,
          ));
      await tester.tap(_shareButton);
      await tester.pumpAndSettle();
      expect(find.text(message), findsOneWidget);
      expect(state.isSendingScreenshare, isFalse);
    });
  }

  for (final (reason, message) in [
    (
      const VideoUnavailable.platformUnsupported(),
      'Screen sharing is unavailable on this platform.'
    ),
    (
      const VideoUnavailable.runtimeUnavailable(),
      'Install FFmpeg to share your screen.'
    ),
    (
      const VideoUnavailable.sourceUnavailable(VideoSource.display),
      'No display capture source is available.'
    ),
    (
      const VideoUnavailable.formatUnavailable(
          VideoMediaFormat.mpegTs(VideoCodec.h264)),
      'No compatible video format is available.'
    ),
    (
      const VideoUnavailable.configurationUnavailable(),
      'Select a valid screenshare configuration in settings.'
    ),
  ]) {
    for (final atProbe in [true, false]) {
      testWidgets(
          'reports ${reason.runtimeType} from ${atProbe ? 'probe' : 'start'}',
          (tester) async {
        final state = StateController();
        _callDesktop(state);
        var starts = 0;
        await _pumpControls(tester,
            state: state,
            actions: VideoControlActions(
              videoCapabilities: () async => atProbe
                  ? VideoCapabilities(
                      send: VideoCapabilityAvailability.unavailable(reason),
                      receive: const VideoCapabilityAvailability.available(),
                      sendSources: const [],
                      receiveFormats: const [],
                    )
                  : _capabilities(available: true),
              isSourceConfigured: (_) async => true,
              requestDisplay: (_) async {
                starts++;
                return VideoStartOutcome.unavailable(reason);
              },
              stop: (_) async => VideoStopOutcome.stopped,
            ));
        await tester.tap(_shareButton);
        await tester.pumpAndSettle();
        expect(find.text(message), findsOneWidget);
        expect(starts, atProbe ? 0 : 1);
      });
    }
  }
}
