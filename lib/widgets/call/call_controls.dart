import 'dart:async';

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/screens/settings/view.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/ui/ui.dart';

class VideoControlActions {
  const VideoControlActions({
    required this.videoCapabilities,
    required this.isSourceConfigured,
    required this.requestDisplay,
    required this.stop,
  });

  final Future<VideoCapabilities> Function() videoCapabilities;
  final Future<bool> Function(VideoSource source) isSourceConfigured;
  final Future<VideoStartOutcome> Function(Contact contact) requestDisplay;
  final Future<VideoStopOutcome> Function(VideoSessionIdentity identity) stop;
}

/// A widget with commonly used controls for a call.
class CallControls extends StatefulWidget {
  const CallControls({super.key, this.videoActions});

  final VideoControlActions? videoActions;

  @override
  State<CallControls> createState() => _CallControlsState();
}

/// Layout height of the call-control sliders: the 20 px hover thumb plus
/// 8 px above and below, so three labelled sliders fit the panel without
/// scrolling.
const double _sliderHeight = 36;

class _CallControlsState extends State<CallControls> {
  late final PeriodicNotifier _notifier;
  late final StreamSubscription<VideoLifecycleEvent> _videoFailures;
  bool _videoBusy = false;

  @override
  void initState() {
    super.initState();
    _notifier = PeriodicNotifier();
    _videoFailures = Provider.of<StateController>(context, listen: false)
        .videoFailures
        .listen(_explainEndedShare);
  }

  @override
  void dispose() {
    unawaited(_videoFailures.cancel());
    _notifier.dispose();
    super.dispose();
  }

  VideoControlActions _videoActions(Telepathy telepathy) {
    return widget.videoActions ??
        VideoControlActions(
          videoCapabilities: telepathy.videoCapabilities,
          isSourceConfigured: (source) => context
              .read<NetworkSettingsController>()
              .isVideoSourceConfigured(source),
          requestDisplay: (contact) => telepathy.requestVideoSource(
            contact: contact,
            source: VideoSource.display,
          ),
          stop: (identity) => telepathy.stopVideoSource(identity: identity),
        );
  }

  Widget _screenshareButton(Telepathy telepathy, StateController state) {
    final contact = state.activeContact;
    final identity = state.sendingScreenshareIdentity;
    final directCall = contact != null &&
        state.callLifecycle == CallLifecycle.active &&
        state.activeRoom == null;
    return TpIconButton(
      semanticLabel: identity != null ? 'Stop screen share' : 'Share screen',
      onPressed: !directCall || _videoBusy
          ? null
          : () => _toggleScreenshare(telepathy, state, contact, identity),
      icon: TpIcon(
        identity != null ? TpIcons.phoneOff : TpIcons.screenshare,
        semanticLabel: 'Screenshare icon',
      ),
    );
  }

  void _openSettings() {
    Navigator.push(
      context,
      TpPageRoute<void>(
        builder: (BuildContext context) => Padding(
          // Keeps the page above the on-screen keyboard, as Scaffold did.
          padding:
              EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
          child: LayoutBuilder(
            builder: (BuildContext context, BoxConstraints constraints) {
              return Title(
                title: 'Telepathy - Settings',
                color: const Color(0xFF000000),
                child: SettingsPage(constraints: constraints),
              );
            },
          ),
        ),
      ),
    );
  }

  /// Starts or stops the local display share. Its state follows the backend's
  /// lifecycle events, so this only issues requests and explains failures.
  Future<void> _toggleScreenshare(Telepathy telepathy, StateController state,
      Contact contact, VideoSessionIdentity? identity) async {
    if (_videoBusy) return;
    final attempt = state.currentCallAttempt;
    bool currentCall() =>
        mounted &&
        state.isCurrentCallAttempt(attempt) &&
        state.callLifecycle == CallLifecycle.active &&
        identical(state.activeContact, contact);
    // A share that started meanwhile turns this press into a no-op, not a stop.
    bool canStart() => currentCall() && !state.isSendingScreenshare;
    final actions = _videoActions(telepathy);
    setState(() => _videoBusy = true);
    try {
      if (identity != null) {
        // Stopped and NotFound both mean the share is gone; its terminal
        // event updates the controls.
        await actions.stop(identity);
        return;
      }
      final capabilities = await actions.videoCapabilities();
      if (!canStart()) return;
      final send = capabilities.send;
      if (send is VideoCapabilityAvailability_Unavailable) {
        _showUnavailable(send.field0);
        return;
      }
      if (!capabilities.sendSources
          .any((c) => c.source == VideoSource.display)) {
        _showUnavailable(
            const VideoUnavailable.sourceUnavailable(VideoSource.display));
        return;
      }
      final configured = await actions.isSourceConfigured(VideoSource.display);
      if (!canStart()) return;
      if (!configured) {
        _showUnavailable(const VideoUnavailable.configurationUnavailable());
        return;
      }
      final outcome = await actions.requestDisplay(contact);
      if (!currentCall()) return;
      switch (outcome) {
        case VideoStartOutcome_Unavailable(:final field0):
          _showUnavailable(field0);
        case VideoStartOutcome_NoSession():
          _showVideoError('The direct call is no longer available.');
        case VideoStartOutcome_AlreadyActive():
          _showVideoError('A screen share is already in progress.');
        case VideoStartOutcome_Failed(:final field0):
          _showVideoError(_endedMessage(field0));
        case VideoStartOutcome_Requested():
          return;
      }
    } finally {
      if (mounted) setState(() => _videoBusy = false);
    }
  }

  void _explainEndedShare(VideoLifecycleEvent event) {
    if (!mounted) return;
    _showVideoError(_endedMessage(event.terminalReason));
  }

  String _endedMessage(VideoTerminalReason? reason) => switch (reason) {
        VideoTerminalReason.rejected =>
          'Your contact could not accept the screen share.',
        VideoTerminalReason.stopped => 'The screen share was stopped.',
        VideoTerminalReason.teardown =>
          'The call ended during the screen share.',
        VideoTerminalReason.transportEnded =>
          'The video connection closed during the screen share.',
        VideoTerminalReason.failed || null => 'Screen sharing failed.',
      };

  void _showVideoError(String message) =>
      showErrorDialog(context, 'Screenshare Unavailable', message);

  void _showUnavailable(VideoUnavailable reason) {
    final message = switch (reason) {
      VideoUnavailable_PlatformUnsupported() =>
        'Screen sharing is unavailable on this platform.',
      VideoUnavailable_RuntimeUnavailable() =>
        'Install FFmpeg to share your screen.',
      VideoUnavailable_SourceUnavailable() =>
        'No display capture source is available.',
      VideoUnavailable_FormatUnavailable() =>
        'No compatible video format is available.',
      VideoUnavailable_ConfigurationUnavailable() =>
        'Select a valid screenshare configuration in settings.',
    };
    _showVideoError(message);
  }

  @override
  Widget build(BuildContext context) {
    final telepathy = context.read<Telepathy>();
    final player = context.read<SoundPlayer>();
    final bool isCompact = context.isCompactControls;

    return Column(
      children: [
        SizedBox(height: isCompact ? 8 : 10),
        Consumer<StateController>(builder:
            (BuildContext context, StateController stateController, _) {
          Widget body;

          if (stateController.isCallActive) {
            body = ListenableBuilder(
                listenable: _notifier,
                builder: (BuildContext context, Widget? child) {
                  return Text(stateController.callDuration,
                      style: const TextStyle(fontSize: 20));
                });
          } else {
            body = Text(stateController.status,
                style: const TextStyle(fontSize: 20));
          }

          return SizedBox(
            height: isCompact ? 30 : 40,
            child: Center(child: body),
          );
        }),
        // The sliders use a dense row height so they fit without scrolling
        // at every regular window size. The scroll view is only a fallback
        // for very short windows, where it keeps the bottom control bar in
        // view (issue #58, case 2). When everything fits it has no scroll
        // extent and simply fills the space the old Spacer absorbed.
        Expanded(
          child: SingleChildScrollView(
            child: Padding(
              padding:
                  EdgeInsets.only(left: 25, right: 25, top: isCompact ? 4 : 20),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Selector<AudioSettingsController, double>(
                    selector: (context, c) => c.outputVolume,
                    builder: (context, outputVolume, child) {
                      final audioSettingsController =
                          context.read<AudioSettingsController>();
                      return Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          const Text('Output Volume',
                              style: TextStyle(fontSize: 15)),
                          TpSlider(
                              value: outputVolume,
                              onChanged: (value) async {
                                await audioSettingsController
                                    .updateOutputVolume(value);
                                telepathy.setOutputVolume(decibel: value);
                              },
                              min: -15,
                              max: 15,
                              height: _sliderHeight,
                              semanticLabel: 'Output Volume',
                              label: '${outputVolume.toStringAsFixed(2)} db'),
                          SizedBox(height: isCompact ? 0 : 2),
                        ],
                      );
                    },
                  ),
                  Selector<AudioSettingsController, double>(
                    selector: (context, c) => c.inputVolume,
                    builder: (context, inputVolume, child) {
                      final audioSettingsController =
                          context.read<AudioSettingsController>();
                      return Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          const Text('Input Volume',
                              style: TextStyle(fontSize: 15)),
                          TpSlider(
                              value: inputVolume,
                              onChanged: (value) async {
                                await audioSettingsController
                                    .updateInputVolume(value);
                                telepathy.setInputVolume(decibel: value);
                              },
                              min: -15,
                              max: 15,
                              height: _sliderHeight,
                              semanticLabel: 'Input Volume',
                              label: '${inputVolume.toStringAsFixed(2)} db'),
                          SizedBox(height: isCompact ? 0 : 2),
                        ],
                      );
                    },
                  ),
                  Selector<AudioSettingsController, double>(
                    selector: (context, c) => c.inputSensitivity,
                    builder: (context, inputSensitivity, child) {
                      final audioSettingsController =
                          context.read<AudioSettingsController>();
                      return Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          const Text('Input Sensitivity',
                              style: TextStyle(fontSize: 15)),
                          TpSlider(
                              value: inputSensitivity,
                              onChanged: (value) async {
                                await audioSettingsController
                                    .updateInputSensitivity(value);
                                telepathy.setRmsThreshold(decimal: value);
                              },
                              min: -16,
                              max: 50,
                              height: _sliderHeight,
                              semanticLabel: 'Input Sensitivity',
                              label:
                                  '${inputSensitivity.toStringAsFixed(2)} db'),
                        ],
                      );
                    },
                  ),
                ],
              ),
            ),
          ),
        ),
        Container(
            decoration: BoxDecoration(
              color: context.tp.colors.bgSunken.withValues(alpha: 0.55),
              borderRadius: const BorderRadius.only(
                  bottomLeft: Radius.circular(10.0),
                  bottomRight: Radius.circular(10.0)),
              border: Border(
                  top: BorderSide(color: context.tp.colors.borderSubtle)),
            ),
            child: Padding(
              padding: EdgeInsets.all(isCompact ? 0 : 5.0),
              child: Center(
                  child: Consumer<StateController>(
                      builder: (BuildContext context,
                              StateController stateController, _) =>
                          Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              TpIconButton(
                                  semanticLabel: stateController.isMuted
                                      ? 'Unmute microphone'
                                      : 'Mute microphone',
                                  onPressed: () async {
                                    if (stateController.isDeafened) {
                                      return;
                                    }

                                    List<int> bytes = stateController.isMuted
                                        ? await readSeaBytes('unmute')
                                        : await readSeaBytes('mute');
                                    otherSoundHandle = await playSoundEffect(
                                      player: player,
                                      bytes: bytes,
                                      sound: stateController.isMuted
                                          ? 'unmute'
                                          : 'mute',
                                    );

                                    stateController.mute();
                                    telepathy.setMuted(
                                        muted: stateController.isMuted);
                                  },
                                  icon: TpIcon(stateController.isDeafened |
                                          stateController.isMuted
                                      ? TpIcons.microphoneOff
                                      : TpIcons.microphone)),
                              TpIconButton(
                                  density: TpDensity.comfortable,
                                  semanticLabel: stateController.isDeafened
                                      ? 'Undeafen'
                                      : 'Deafen',
                                  onPressed: () async {
                                    List<int> bytes = stateController.isDeafened
                                        ? await readSeaBytes('deafen')
                                        : await readSeaBytes('undeafen');
                                    otherSoundHandle = await playSoundEffect(
                                      player: player,
                                      bytes: bytes,
                                      sound: stateController.isDeafened
                                          ? 'deafen'
                                          : 'undeafen',
                                    );

                                    stateController.deafen();
                                    telepathy.setDeafened(
                                        deafened: stateController.isDeafened);

                                    if (stateController.isDeafened &&
                                        stateController.isMuted) {
                                      telepathy.setMuted(muted: true);
                                    } else {
                                      telepathy.setMuted(muted: false);
                                    }
                                  },
                                  icon: TpIcon(
                                      stateController.isDeafened
                                          ? TpIcons.speakerOff
                                          : TpIcons.speaker,
                                      size: 28)),
                              TpIconButton(
                                  semanticLabel: 'Settings',
                                  onPressed: _openSettings,
                                  icon: const TpIcon(TpIcons.settings)),
                              const SizedBox(width: 1),
                              if (!kIsWeb &&
                                  !Platform.isAndroid &&
                                  !Platform.isIOS)
                                _screenshareButton(telepathy, stateController),
                            ],
                          ))),
            ))
      ],
    );
  }
}
