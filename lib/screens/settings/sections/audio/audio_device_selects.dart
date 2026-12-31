import 'dart:async';

import 'package:collection/collection.dart';
import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/ui/ui.dart';

/// The fields for the input and the output device. A saved device that is not
/// connected stays in its field, under a warning.
class AudioDeviceSelects extends StatelessWidget {
  final BoxConstraints constraints;

  const AudioDeviceSelects({super.key, required this.constraints});

  @override
  Widget build(BuildContext context) {
    final telepathy = context.read<Telepathy>();
    final player = context.read<SoundPlayer>();
    final audioSettingsController = context.read<AudioSettingsController>();

    return Selector<StateController, bool>(
      selector: (context, controller) => controller.blockAudioChanges,
      builder: (BuildContext context, bool blockAudioChanges, _) {
        if (!kIsWeb) {
          return Selector2<AudioDevices, AudioSettingsController,
              _DeviceDropdownState>(
            selector: (context, audioDevices, audioSettingsController) =>
                _DeviceDropdownState(
              inputDevices:
                  List<AudioDevice>.unmodifiable(audioDevices.inputDevices),
              outputDevices:
                  List<AudioDevice>.unmodifiable(audioDevices.outputDevices),
              selectedInputDevice: audioSettingsController.inputDeviceId,
              selectedOutputDevice: audioSettingsController.outputDeviceId,
              selectedInputName: audioSettingsController.inputDeviceName,
              selectedOutputName: audioSettingsController.outputDeviceName,
              hasLoadedDevices: audioDevices.hasLoadedDevices,
            ),
            builder: (BuildContext context, _DeviceDropdownState state, _) {
              final inputInitialSelection = state.selectedInputDevice ?? '';
              final outputInitialSelection = state.selectedOutputDevice ?? '';
              final inputUnavailable = state.hasLoadedDevices &&
                  inputInitialSelection.isNotEmpty &&
                  !state.inputDevices
                      .any((device) => device.id == inputInitialSelection);
              final outputUnavailable = state.hasLoadedDevices &&
                  outputInitialSelection.isNotEmpty &&
                  !state.outputDevices
                      .any((device) => device.id == outputInitialSelection);

              final double width = constraints.maxWidth < 650
                  ? constraints.maxWidth
                  : (constraints.maxWidth - 20) / 2;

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
                            ...state.inputDevices.map((device) => device.id),
                          ])),
                          label: 'Input Device',
                          items: _deviceItems(
                            state.inputDevices,
                            missingId:
                                inputUnavailable ? inputInitialSelection : null,
                            missingName: state.selectedInputName,
                          ),
                          value: inputInitialSelection,
                          enabled: !blockAudioChanges,
                          onSelected: (String value) {
                            final String? id = value.isEmpty ? null : value;
                            unawaited(audioSettingsController.updateInputDevice(
                                id,
                                name: _deviceName(state.inputDevices, id)));
                            unawaited(telepathy.setInputDevice(deviceId: id));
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
                            ...state.outputDevices.map((device) => device.id),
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
                                    name:
                                        _deviceName(state.outputDevices, id)));
                            unawaited(telepathy.setOutputDevice(deviceId: id));
                            unawaited(player.updateOutputDevice(deviceId: id));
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
