import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/material.dart' hide Overlay;
import 'package:flutter_svg/flutter_svg.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/screens/settings/view.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';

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

class _PendingVideoAction {
  const _PendingVideoAction(this.attempt, this.stopIdentity);

  final int attempt;
  final VideoSessionIdentity? stopIdentity;

  bool blocks(int nextAttempt, VideoSessionIdentity? nextStop) =>
      nextAttempt == attempt &&
      (nextStop == null || identical(nextStop, stopIdentity));
}

/// A widget with commonly used controls for a call.
class CallControls extends StatefulWidget {
  const CallControls({super.key, this.videoActions});

  final VideoControlActions? videoActions;

  @override
  State<CallControls> createState() => _CallControlsState();
}

class _CallControlsState extends State<CallControls> {
  late final PeriodicNotifier _notifier;
  _PendingVideoAction? _pendingVideoAction;

  @override
  void initState() {
    super.initState();
    _notifier = PeriodicNotifier();
  }

  @override
  void dispose() {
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
    final attempt = state.currentCallAttempt;
    final contact = state.activeContact;
    final identity = state.sendingScreenshareIdentity;
    return IconButton(
      onPressed: attempt == null ||
              contact == null ||
              state.callLifecycle != CallLifecycle.active ||
              state.activeRoom != null ||
              (_pendingVideoAction?.blocks(attempt, identity) ?? false)
          ? null
          : () =>
              _toggleScreenshare(telepathy, state, attempt, contact, identity),
      icon: SvgPicture.asset(
        identity != null
            ? 'assets/icons/PhoneOff.svg'
            : 'assets/icons/Screenshare.svg',
        semanticsLabel: 'Screenshare icon',
      ),
    );
  }

  Future<void> _toggleScreenshare(Telepathy telepathy, StateController state,
      int attempt, Contact contact, VideoSessionIdentity? identity) async {
    bool currentCall() =>
        mounted &&
        state.isCurrentCallAttempt(attempt) &&
        state.callLifecycle == CallLifecycle.active &&
        state.activeRoom == null &&
        identical(state.activeContact, contact);
    if (!currentCall() ||
        (_pendingVideoAction?.blocks(attempt, identity) ?? false) ||
        !identical(identity, state.sendingScreenshareIdentity)) {
      return;
    }
    final action = _PendingVideoAction(attempt, identity);
    setState(() => _pendingVideoAction = action);
    final actions = _videoActions(telepathy);
    try {
      if (identity != null) {
        if (!state.stopSendingScreenshare(identity)) return;
        // Stopped and NotFound both confirm this identity is gone.
        await actions.stop(identity);
        return;
      }
      bool canStart() =>
          currentCall() &&
          identical(_pendingVideoAction, action) &&
          !state.isSendingScreenshare;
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
      if (!currentCall() || !identical(_pendingVideoAction, action)) {
        return;
      }
      switch (outcome) {
        case VideoStartOutcome_Unavailable(:final field0):
          _showUnavailable(field0);
        case VideoStartOutcome_NoSession():
          _showVideoError('The direct call is no longer available.');
        case VideoStartOutcome_AlreadyActive():
          _showVideoError('A screen share is already in progress.');
        case VideoStartOutcome_Failed(:final field0):
          _showVideoError(switch (field0) {
            VideoTerminalReason.rejected => 'The screen share was rejected.',
            VideoTerminalReason.stopped => 'The screen share was stopped.',
            VideoTerminalReason.teardown =>
              'The call ended before sharing started.',
            VideoTerminalReason.transportEnded =>
              'The video connection closed before sharing started.',
            VideoTerminalReason.failed => 'Screen sharing failed to start.',
          });
        case VideoStartOutcome_Requested():
          return;
      }
    } finally {
      if (mounted && identical(_pendingVideoAction, action)) {
        setState(() => _pendingVideoAction = null);
      }
    }
  }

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
        // The sliders live in a scrollable region so the bottom control bar
        // is never pushed out of view on short layouts (issue #58, case 2).
        // When everything fits, the scroll view simply fills the space the
        // old Spacer absorbed.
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
                          Slider(
                              value: outputVolume,
                              onChanged: (value) async {
                                await audioSettingsController
                                    .updateOutputVolume(value);
                                telepathy.setOutputVolume(decibel: value);
                              },
                              min: -15,
                              max: 15,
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
                          Slider(
                              value: inputVolume,
                              onChanged: (value) async {
                                await audioSettingsController
                                    .updateInputVolume(value);
                                telepathy.setInputVolume(decibel: value);
                              },
                              min: -15,
                              max: 15,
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
                          Slider(
                              value: inputSensitivity,
                              onChanged: (value) async {
                                await audioSettingsController
                                    .updateInputSensitivity(value);
                                telepathy.setRmsThreshold(decimal: value);
                              },
                              min: -16,
                              max: 50,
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
              color: Theme.of(context).colorScheme.secondaryContainer,
              borderRadius: const BorderRadius.only(
                  bottomLeft: Radius.circular(10.0),
                  bottomRight: Radius.circular(10.0)),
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
                              IconButton(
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
                                  icon: SvgPicture.asset(
                                      stateController.isDeafened |
                                              stateController.isMuted
                                          ? 'assets/icons/MicrophoneOff.svg'
                                          : 'assets/icons/Microphone.svg',
                                      width: 24)),
                              IconButton(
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
                                  visualDensity: VisualDensity.comfortable,
                                  icon: SvgPicture.asset(
                                      stateController.isDeafened
                                          ? 'assets/icons/SpeakerOff.svg'
                                          : 'assets/icons/Speaker.svg',
                                      width: 28)),
                              IconButton(
                                  onPressed: () {
                                    Navigator.push(
                                        context,
                                        MaterialPageRoute(
                                          builder: (context) => Scaffold(body:
                                              LayoutBuilder(builder:
                                                  (BuildContext context,
                                                      BoxConstraints
                                                          constraints) {
                                            return Title(
                                              title: 'Telepathy - Settings',
                                              color: const Color(0xFF000000),
                                              child: SettingsPage(
                                                constraints: constraints,
                                              ),
                                            );
                                          })),
                                        ));
                                  },
                                  icon: SvgPicture.asset(
                                      'assets/icons/Settings.svg')),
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
