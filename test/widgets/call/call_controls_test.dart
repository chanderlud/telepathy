import 'dart:async';
import 'dart:typed_data';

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
import 'package:telepathy/widgets/call/call_controls.dart';

import '../../support/control_finders.dart';
import '../../support/fake_contact.dart';
import '../../support/test_page.dart';

class _OpaqueTelepathy implements Telepathy {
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

Future<void> _pumpControls(
  WidgetTester tester, {
  required StateController state,
  required VideoControlActions actions,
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
      Provider<Telepathy>.value(value: _OpaqueTelepathy()),
      Provider<SoundPlayer>.value(value: _OpaquePlayer()),
    ],
  );
}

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
  state.promotePendingCallAttempt(state.setPendingContact(
    FakeContact(id: 'desktop-peer', contactNickname: 'Desktop'),
  ));
}

void main() {
  setUp(() {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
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
    state.promotePendingCallAttempt(state.setPendingContact(
      FakeContact(id: 'desktop-peer', contactNickname: 'Desktop'),
    ));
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
