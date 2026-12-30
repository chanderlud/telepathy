import 'dart:async';

import 'package:collection/collection.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/constants/audio_constants.dart';
import 'package:telepathy/core/calls/microphone_permission.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/logging/frontend_errors.dart';
import 'package:telepathy/widgets/dialogs.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/widgets/meters/index.dart';
import 'package:telepathy/ui/ui.dart';

class AudioSettings extends StatefulWidget {
  final BoxConstraints constraints;

  const AudioSettings({super.key, required this.constraints});

  @override
  State<StatefulWidget> createState() => _AudioSettingsState();
}

class _AudioSettingsState extends State<AudioSettings> {
  late final AudioDevices _audioDevices;
  bool testCooldown = false;
  bool _changingRingtone = false;

  /// How many models were refused. The select shows a pick by itself, so it
  /// starts anew after a refusal.
  int _refusedModels = 0;

  @override
  void initState() {
    super.initState();
    _audioDevices = context.read<AudioDevices>();
    _audioDevices.startUpdates();
  }

  /// Lets the user pick a new ringtone. Closing the picker without a file
  /// removes the current one.
  Future<void> _changeCustomRingtone(Telepathy telepathy) async {
    final preferencesController = context.read<PreferencesController>();
    // One change at a time, so a slow conversion cannot replace a later choice.
    setState(() => _changingRingtone = true);
    try {
      final file = await FilePicker.pickFile(
        type: FileType.custom,
        allowedExtensions: ['wav'],
      );
      final path = file?.path;

      if (path != null) {
        await preferencesController.selectCustomRingtone(path, telepathy);
      } else {
        await preferencesController.clearCustomRingtone(telepathy);
      }
    } catch (error) {
      DebugConsole.error(
          'Failed to change the custom ringtone: ${errorText(error)}');
      if (mounted) {
        showErrorDialog(
          context,
          'Could Not Use Ringtone',
          error is DartError ? error.message : 'The ringtone was not saved.',
        );
      }
    } finally {
      if (mounted) {
        setState(() => _changingRingtone = false);
      }
    }
  }

  /// Turns noise suppression off, or on with the model named [value].
  Future<void> _selectNoiseSuppression(
      String value, Telepathy telepathy) async {
    final audioSettingsController = context.read<AudioSettingsController>();
    final bool wasOn = audioSettingsController.useDenoise;
    void use(bool denoise) {
      unawaited(audioSettingsController.updateUseDenoise(denoise));
      telepathy.setDenoise(denoise: denoise);
    }

    if (value == 'Off') {
      use(false);
      return;
    }
    use(true);
    try {
      await audioSettingsController.selectDenoiseModel(value, telepathy);
    } catch (error) {
      DebugConsole.error('Could not use the noise suppression model $value: '
          '${errorText(error)}');
      if (!wasOn) use(false);
      if (mounted) {
        setState(() => _refusedModels++);
        showErrorDialog(
          context,
          'Could Not Use Noise Suppression Model',
          error is DartError ? error.message : 'The model could not be loaded.',
        );
      }
    }
  }

  Widget _settingsSwitchRow({
    required String label,
    required Widget trailing,
  }) {
    return Row(
      mainAxisAlignment: MainAxisAlignment.spaceBetween,
      mainAxisSize: MainAxisSize.max,
      children: [
        Expanded(child: Text(label, style: const TextStyle(fontSize: 18))),
        trailing,
      ],
    );
  }

  @override
  void activate() {
    super.activate();
    _audioDevices.startUpdates();
  }

  @override
  void deactivate() {
    _audioDevices.pauseUpdates();
    super.deactivate();
  }

  @override
  Widget build(BuildContext context) {
    final telepathy = context.read<Telepathy>();
    final player = context.read<SoundPlayer>();
    final audioSettingsController = context.read<AudioSettingsController>();

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        const Text(
          'Audio Options',
          style: TextStyle(fontSize: 20),
        ),
        const SizedBox(height: 17),
        Selector<StateController, bool>(
          selector: (context, controller) => controller.blockAudioChanges,
          builder: (BuildContext context, bool blockAudioChanges, _) {
            if (!kIsWeb) {
              return Selector2<AudioDevices, AudioSettingsController,
                  _DeviceDropdownState>(
                selector: (context, audioDevices, audioSettingsController) =>
                    _DeviceDropdownState(
                  inputDevices:
                      List<AudioDevice>.unmodifiable(audioDevices.inputDevices),
                  outputDevices: List<AudioDevice>.unmodifiable(
                      audioDevices.outputDevices),
                  selectedInputDevice: audioSettingsController.inputDeviceId,
                  selectedOutputDevice: audioSettingsController.outputDeviceId,
                  selectedInputName: audioSettingsController.inputDeviceName,
                  selectedOutputName: audioSettingsController.outputDeviceName,
                  hasLoadedDevices: audioDevices.hasLoadedDevices,
                ),
                builder: (BuildContext context, _DeviceDropdownState state, _) {
                  final inputInitialSelection = state.selectedInputDevice ?? '';
                  final outputInitialSelection =
                      state.selectedOutputDevice ?? '';
                  final inputUnavailable = state.hasLoadedDevices &&
                      inputInitialSelection.isNotEmpty &&
                      !state.inputDevices
                          .any((device) => device.id == inputInitialSelection);
                  final outputUnavailable = state.hasLoadedDevices &&
                      outputInitialSelection.isNotEmpty &&
                      !state.outputDevices
                          .any((device) => device.id == outputInitialSelection);

                  final double width = widget.constraints.maxWidth < 650
                      ? widget.constraints.maxWidth
                      : (widget.constraints.maxWidth - 20) / 2;

                  return Wrap(
                    spacing: 20,
                    runSpacing: 20,
                    children: [
                      SizedBox(
                        width: width,
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            if (inputUnavailable) ...[
                              _unavailableDeviceWarning(
                                context,
                                'Selected input device is unavailable',
                              ),
                              const SizedBox(height: 6),
                            ],
                            TpSelect<String>(
                              key: ValueKey(Object.hashAll([
                                inputInitialSelection,
                                ...state.inputDevices
                                    .map((device) => device.id),
                              ])),
                              label: 'Input Device',
                              items: _deviceItems(
                                state.inputDevices,
                                missingId: inputUnavailable
                                    ? inputInitialSelection
                                    : null,
                                missingName: state.selectedInputName,
                              ),
                              value: inputInitialSelection,
                              enabled: !blockAudioChanges,
                              onSelected: (String value) {
                                final String? id = value.isEmpty ? null : value;
                                unawaited(audioSettingsController
                                    .updateInputDevice(id,
                                        name: _deviceName(
                                            state.inputDevices, id)));
                                unawaited(
                                    telepathy.setInputDevice(deviceId: id));
                              },
                              width: width,
                            ),
                          ],
                        ),
                      ),
                      SizedBox(
                        width: width,
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            if (outputUnavailable) ...[
                              _unavailableDeviceWarning(
                                context,
                                'Selected output device is unavailable',
                              ),
                              const SizedBox(height: 6),
                            ],
                            TpSelect<String>(
                              key: ValueKey(Object.hashAll([
                                outputInitialSelection,
                                ...state.outputDevices
                                    .map((device) => device.id),
                              ])),
                              label: 'Output Device',
                              items: _deviceItems(
                                state.outputDevices,
                                missingId: outputUnavailable
                                    ? outputInitialSelection
                                    : null,
                                missingName: state.selectedOutputName,
                              ),
                              value: outputInitialSelection,
                              enabled: !blockAudioChanges,
                              onSelected: (String value) {
                                final String? id = value.isEmpty ? null : value;
                                unawaited(audioSettingsController
                                    .updateOutputDevice(id,
                                        name: _deviceName(
                                            state.outputDevices, id)));
                                unawaited(
                                    telepathy.setOutputDevice(deviceId: id));
                                unawaited(
                                    player.updateOutputDevice(deviceId: id));
                              },
                              width: width,
                            ),
                          ],
                        ),
                      ),
                    ],
                  );
                },
              );
            }

            return const SizedBox.shrink();
          },
        ),
        if (!kIsWeb) const SizedBox(height: 20),
        Row(children: [
          Selector<StateController, (bool, bool)>(
            selector: (context, controller) =>
                (controller.inAudioTest, controller.hasLiveCall),
            builder: (BuildContext context, state, _) {
              final (inAudioTest, hasLiveCall) = state;
              final stateController = context.read<StateController>();
              return TpButton(
                label: inAudioTest ? 'End Test' : 'Sound Test',
                width: 80,
                height: 25,
                onPressed: hasLiveCall
                    ? null
                    : () async {
                        if (testCooldown) {
                          return;
                        } else {
                          setState(() {
                            testCooldown = true;
                          });
                          Future.delayed(const Duration(milliseconds: 100), () {
                            if (!mounted) return;
                            setState(() {
                              testCooldown = false;
                            });
                          });
                        }

                        if (inAudioTest) {
                          // The running test reports its own end.
                          await telepathy.endCall();
                        } else {
                          try {
                            await requireMicrophonePermission();
                            await stateController
                                .runAudioTest(telepathy.audioTest);
                          } on DartError catch (e) {
                            if (!context.mounted) return;
                            showErrorDialog(
                                context, 'Error in Audio Test', e.message);
                          }
                        }
                      },
              );
            },
          ),
          const SizedBox(width: 20),
          Selector<StatisticsController, double>(
            selector: (context, controller) => controller.inputLevel,
            builder: (BuildContext context, double inputLevel, _) {
              return AudioLevel(
                  level: inputLevel,
                  numRectangles: (widget.constraints.maxWidth - 145) ~/ 13.5);
            },
          ),
        ]),
        const SizedBox(height: 20),
        Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          mainAxisSize: MainAxisSize.max,
          children: [
            const Expanded(
                child:
                    Text('Noise Suppression', style: TextStyle(fontSize: 18))),
            Selector<AudioSettingsController, (bool, String?)>(
              selector: (context, controller) =>
                  (controller.useDenoise, controller.denoiseModel),
              builder: (BuildContext context, state, _) {
                final (useDenoise, denoiseModel) = state;
                return TpSelect<String>(
                    key: ValueKey<int>(_refusedModels),
                    items: const [
                      TpSelectItem(value: 'Off', label: 'Off'),
                      TpSelectItem(value: 'Vanilla', label: 'Vanilla'),
                      TpSelectItem(value: 'Hogwash', label: 'Hogwash'),
                    ],
                    value: useDenoise ? (denoiseModel ?? 'Vanilla') : 'Off',
                    onSelected: (String value) =>
                        unawaited(_selectNoiseSuppression(value, telepathy)));
              },
            ),
          ],
        ),
        const SizedBox(height: 5),
        _settingsSwitchRow(
          label: 'Play Custom Ringtones',
          trailing: Selector<PreferencesController, bool>(
            selector: (context, controller) => controller.playCustomRingtones,
            builder: (BuildContext context, bool playCustomRingtones, _) {
              return TpSwitch(
                  value: playCustomRingtones,
                  semanticLabel: 'Play Custom Ringtones',
                  onChanged: (play) {
                    unawaited(context
                        .read<PreferencesController>()
                        .updatePlayCustomRingtones(play));
                    telepathy.setPlayCustomRingtones(play: play);
                  });
            },
          ),
        ),
        const SizedBox(height: 15),
        // The file name moves below a button that large text has made wide.
        Wrap(
          alignment: WrapAlignment.spaceBetween,
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: 10,
          runSpacing: 5,
          children: [
            TpButton(
                label: 'Select custom ringtone file',
                onPressed: _changingRingtone
                    ? null
                    : () => _changeCustomRingtone(telepathy)),
            Selector<PreferencesController, String?>(
              selector: (context, controller) => controller.customRingtoneFile,
              builder: (BuildContext context, String? customRingtoneFile, _) {
                return Text(customRingtoneFile ?? '',
                    style: const TextStyle(fontSize: 16));
              },
            ),
          ],
        ),
        const SizedBox(height: 20),
        const Text('Sound Effect Volume', style: TextStyle(fontSize: 16)),
        Selector<AudioSettingsController, double>(
          selector: (context, controller) => controller.soundVolume,
          builder: (BuildContext context, double soundVolume, _) {
            return TpSlider(
                value: soundVolume,
                semanticLabel: 'Sound Effect Volume',
                onChanged: (value) {
                  unawaited(audioSettingsController.updateSoundVolume(value));
                  player.updateOutputVolume(volume: value);
                },
                min: minSoundVolume,
                max: maxSoundVolume,
                label: '${soundVolume.toStringAsFixed(2)} db');
          },
        ),
        const SizedBox(height: 5),
        _settingsSwitchRow(
          label: 'Enable Efficiency Mode',
          trailing: Selector<PreferencesController, bool>(
            selector: (context, controller) => controller.efficiencyMode,
            builder: (BuildContext context, bool efficiencyMode, _) {
              return TpSwitch(
                  value: efficiencyMode,
                  semanticLabel: 'Enable Efficiency Mode',
                  onChanged: (enabled) {
                    unawaited(context
                        .read<PreferencesController>()
                        .updateEfficiencyMode(enabled));
                    telepathy.setEfficiencyMode(enabled: enabled);
                  });
            },
          ),
        ),
        Consumer<NetworkSettingsController>(
          builder: (BuildContext context,
              NetworkSettingsController networkSettingsController, _) {
            final codecConfig = networkSettingsController.codecConfig;
            final bool codecEnabled = codecConfig.enabled;
            final bool codecVbr = codecConfig.vbr;
            final double residualBits = codecConfig.residualBits
                .clamp(minResidualBits, maxResidualBits);
            final int vbrEffort =
                codecConfig.vbrEffort.clamp(0, maxVbrEffort).toInt();
            void updateCodec({
              bool? enabled,
              bool? vbr,
              double? residualBits,
              int? vbrEffort,
            }) {
              unawaited(networkSettingsController.updateCodec(
                enabled: enabled,
                vbr: vbr,
                residualBits: residualBits,
                vbrEffort: vbrEffort,
              ));
              context.read<Telepathy>().setCodecConfig(
                  config: networkSettingsController.codecConfig);
            }

            final String vbrEffortLabel = vbrEffort == 0
                ? 'Off'
                : vbrEffort == recommendedVbrEffort
                    ? '$vbrEffort (Recommended)'
                    : '$vbrEffort';

            return Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                const SizedBox(height: 12),
                _settingsSwitchRow(
                  label: 'Enable Codec',
                  trailing: TpSwitch(
                    value: codecEnabled,
                    semanticLabel: 'Enable Codec',
                    onChanged: (enabled) {
                      updateCodec(enabled: enabled);
                    },
                  ),
                ),
                if (codecEnabled) ...[
                  const SizedBox(height: 12),
                  _settingsSwitchRow(
                    label: 'Variable Bitrate (VBR)',
                    trailing: TpSwitch(
                      value: codecVbr,
                      semanticLabel: 'Variable Bitrate (VBR)',
                      onChanged: (vbr) {
                        updateCodec(vbr: vbr);
                      },
                    ),
                  ),
                  if (codecVbr) ...[
                    const SizedBox(height: 12),
                    _settingsSwitchRow(
                      label: 'VBR Effort',
                      trailing: Text(
                        vbrEffortLabel,
                        style: const TextStyle(fontSize: 16),
                      ),
                    ),
                    // A slider needs at least one step to move between.
                    if (maxVbrEffort > 0)
                      TpSlider(
                        min: 0,
                        max: maxVbrEffort.toDouble(),
                        divisions: maxVbrEffort,
                        value: vbrEffort.toDouble(),
                        label: vbrEffortLabel,
                        semanticLabel: 'VBR Effort',
                        onChanged: (value) {
                          updateCodec(vbrEffort: value.round());
                        },
                      ),
                  ],
                  const SizedBox(height: 12),
                  const Text(
                    'Residual Bits',
                    style: TextStyle(fontSize: 18),
                  ),
                  TpSlider(
                    min: minResidualBits,
                    max: maxResidualBits,
                    value: residualBits,
                    label: residualBits.toStringAsFixed(1),
                    semanticLabel: 'Residual Bits',
                    onChanged: (value) {
                      updateCodec(residualBits: value);
                    },
                  ),
                ],
              ],
            );
          },
        ),
      ],
    );
  }
}

/// A saved device [missingId] that is not connected is listed as a disabled
/// row, so that the field still names it.
List<TpSelectItem<String>> _deviceItems(
  List<AudioDevice> devices, {
  required String? missingId,
  required String? missingName,
}) {
  return [
    if (missingId != null)
      TpSelectItem(
        value: missingId,
        label: missingName ?? 'Unknown device',
        enabled: false,
      ),
    for (final AudioDevice device in devices)
      TpSelectItem(value: device.id, label: device.name),
  ];
}

String? _deviceName(List<AudioDevice> devices, String? id) {
  if (id == null) return null;
  return devices.firstWhereOrNull((device) => device.id == id)?.name;
}

Widget _unavailableDeviceWarning(BuildContext context, String message) {
  return Container(
    width: double.infinity,
    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
    decoration: BoxDecoration(
      color: context.tp.colors.warning.withValues(alpha: 0.16),
      borderRadius: BorderRadius.circular(12),
    ),
    child: Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        TpIcon(TpIcons.warning, color: context.tp.colors.warning, size: 18),
        const SizedBox(width: 5),
        Flexible(
          child: Text(
            message,
            style:
                TextStyle(color: context.tp.colors.warningText, fontSize: 13),
          ),
        ),
      ],
    ),
  );
}

class _DeviceDropdownState {
  final List<AudioDevice> inputDevices;
  final List<AudioDevice> outputDevices;
  final String? selectedInputDevice;
  final String? selectedOutputDevice;
  final String? selectedInputName;
  final String? selectedOutputName;
  final bool hasLoadedDevices;

  _DeviceDropdownState({
    required this.inputDevices,
    required this.outputDevices,
    required this.selectedInputDevice,
    required this.selectedOutputDevice,
    required this.selectedInputName,
    required this.selectedOutputName,
    required this.hasLoadedDevices,
  });

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is _DeviceDropdownState &&
          runtimeType == other.runtimeType &&
          const ListEquality().equals(inputDevices, other.inputDevices) &&
          const ListEquality().equals(outputDevices, other.outputDevices) &&
          selectedInputDevice == other.selectedInputDevice &&
          selectedOutputDevice == other.selectedOutputDevice &&
          selectedInputName == other.selectedInputName &&
          selectedOutputName == other.selectedOutputName &&
          hasLoadedDevices == other.hasLoadedDevices;

  @override
  int get hashCode => Object.hash(
        const ListEquality().hash(inputDevices),
        const ListEquality().hash(outputDevices),
        selectedInputDevice,
        selectedOutputDevice,
        selectedInputName,
        selectedOutputName,
        hasLoadedDevices,
      );
}
