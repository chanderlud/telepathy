import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/material.dart';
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

import '../../support/fake_contact.dart';

class _OpaqueTelepathy implements Telepathy {
  _OpaqueTelepathy({this.activeShare});

  final VideoLifecycleEvent? activeShare;

  @override
  Future<VideoLifecycleEvent?> activeVideoSession(
          {required Contact contact}) async =>
      activeShare;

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
  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider.value(value: state),
        ChangeNotifierProvider.value(value: audio),
        Provider<Telepathy>.value(value: _OpaqueTelepathy()),
        Provider<SoundPlayer>.value(value: _OpaquePlayer()),
      ],
      child: MaterialApp(
          home: Scaffold(body: CallControls(videoActions: actions))),
    ),
  );
}

Future<void> _publishActive(
        StateController state, VideoLifecycleEvent active) =>
    state.refreshVideoSession(
        _OpaqueTelepathy(activeShare: active).activeVideoSession,
        notification: active);

final _shareButton = find.ancestor(
  of: find.bySemanticsLabel('Screenshare icon'),
  matching: find.byType(IconButton),
);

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

  testWidgets('desktop control requests display and locally stops its identity',
      (tester) async {
    final state = StateController();
    final contact = FakeContact(id: 'desktop-peer', contactNickname: 'Desktop');
    final identity = _identity();
    var requestCalls = 0;
    final stopped = <VideoSessionIdentity>[];
    final actions = VideoControlActions(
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
    );
    state.promotePendingCallAttempt(state.setPendingContact(contact));

    await _pumpControls(tester, state: state, actions: actions);
    expect(find.bySemanticsLabel('Screenshare icon'), findsOneWidget);
    final screenshareButton = find.ancestor(
      of: find.bySemanticsLabel('Screenshare icon'),
      matching: find.byType(IconButton),
    );
    tester.widget<IconButton>(screenshareButton).onPressed!();
    await tester.pump();

    expect(requestCalls, 1);
    expect(state.isSendingScreenshare, isFalse,
        reason: 'request acceptance must not create pending UI');

    await _publishActive(
        state,
        VideoLifecycleEvent(
          identity: identity,
          role: VideoRole.sender,
          source: VideoSource.display,
          phase: VideoPhase.active,
        ));
    await tester.pump();
    tester.widget<IconButton>(screenshareButton).onPressed!();
    await tester.pump();

    expect(stopped, [identity]);
    expect(state.isSendingScreenshare, isFalse,
        reason: 'local stop clears the existing sending state immediately');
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
    final screenshareButton = find.ancestor(
      of: find.bySemanticsLabel('Screenshare icon'),
      matching: find.byType(IconButton),
    );
    tester.widget<IconButton>(screenshareButton).onPressed!();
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
    await _publishActive(
        state,
        VideoLifecycleEvent(
            identity: identity,
            role: VideoRole.sender,
            source: VideoSource.display,
            phase: VideoPhase.active));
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
    final press = tester.widget<IconButton>(_shareButton).onPressed!;
    press();
    press();
    await tester.pump();
    expect(probes, 0);
    expect(stopped, [identity]);
    expect(starts, 0);
    expect(state.isSendingScreenshare, isFalse);
    stopping.complete(VideoStopOutcome.notFound);
    await tester.pump();
    expect(find.byType(Dialog), findsNothing);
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
    await _publishActive(
        state,
        VideoLifecycleEvent(
            identity: _identity(),
            role: VideoRole.sender,
            source: VideoSource.display,
            phase: VideoPhase.active));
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
      final press = tester.widget<IconButton>(_shareButton).onPressed!;
      press();
      press();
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
    expect(find.byType(AlertDialog), findsNothing);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets(
      'a late Requested result after redial leaves the authoritative empty slot idle',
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
    await tester.pump();
    await state.refreshVideoSession(_OpaqueTelepathy().activeVideoSession,
        notification: VideoLifecycleEvent(
          identity: _identity(),
          source: VideoSource.display,
          role: VideoRole.sender,
          phase: VideoPhase.active,
        ));
    expect(state.isSendingScreenshare, isFalse);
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
      'The screen share was rejected.'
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
