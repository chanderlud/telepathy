import 'dart:async';

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/logging/frontend_errors.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/ui/ui.dart';

class AudioDeviceSelects extends StatelessWidget {
  final BoxConstraints constraints;

  const AudioDeviceSelects({super.key, required this.constraints});

  @override
  Widget build(BuildContext context) {
    if (kIsWeb) return const SizedBox.shrink();

    final double gap = context.tp.space.gutter;
    final double width = constraints.maxWidth < 650
        ? constraints.maxWidth
        : (constraints.maxWidth - gap) / 2;

    return Wrap(
      spacing: gap,
      runSpacing: gap,
      children: [
        for (final direction in AudioDeviceDirection.values)
          SizedBox(
            width: width,
            child: _AudioDeviceSelect(direction: direction, width: width),
          ),
      ],
    );
  }
}

class _AudioDeviceSelect extends StatefulWidget {
  const _AudioDeviceSelect({required this.direction, required this.width});

  final AudioDeviceDirection direction;
  final double width;

  @override
  State<_AudioDeviceSelect> createState() => _AudioDeviceSelectState();
}

class _AudioDeviceSelectState extends State<_AudioDeviceSelect> {
  String? _switchError;

  Future<void> _selectDevice(TpSelectItem<String> item) async {
    final settings = context.read<AudioSettingsController>();
    setState(() => _switchError = null);
    try {
      await settings.selectDevice(
        direction: widget.direction,
        deviceId: item.value.isEmpty ? null : item.value,
        name: item.label,
        telepathy: context.read<Telepathy>(),
        player: context.read<SoundPlayer>(),
      );
    } catch (error) {
      DebugConsole.warn('Could not switch ${widget.direction.name} device '
          'to ${item.label}: ${errorText(error)}');
      if (!mounted) return;
      setState(() {
        _switchError = 'Could not switch to ${item.label}. '
            'Try again or choose another device.';
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final settings = context.watch<AudioSettingsController>();
    final devices = context.watch<AudioDevices>();
    final bool input = widget.direction == AudioDeviceDirection.input;
    final deviceList = input ? devices.inputDevices : devices.outputDevices;
    final selectedId =
        (input ? settings.inputDeviceId : settings.outputDeviceId) ?? '';
    final pending = settings.pendingDeviceName(widget.direction);
    final unavailable = devices.hasLoadedDevices &&
        !deviceList.any((device) => device.id == selectedId);
    final items = <TpSelectItem<String>>[
      if (unavailable)
        TpSelectItem(
          value: selectedId,
          label:
              (input ? settings.inputDeviceName : settings.outputDeviceName) ??
                  'Unknown device',
          enabled: false,
        ),
      for (final device in deviceList)
        TpSelectItem(value: device.id, label: device.name),
    ];

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (unavailable) ...[
          _unavailableDeviceWarning(context,
              'Selected ${widget.direction.name} device is unavailable'),
          SizedBox(height: theme.space.sm),
        ],
        TpSelect<String>(
          label: input ? 'Input Device' : 'Output Device',
          items: items,
          value: selectedId,
          enabled: pending == null,
          showSelectionImmediately: false,
          onSelected: (value) {
            if (value == selectedId) return;
            unawaited(
                _selectDevice(items.firstWhere((item) => item.value == value)));
          },
          width: widget.width,
        ),
        if (pending != null || _switchError != null)
          Padding(
            padding: EdgeInsets.only(top: theme.space.sm),
            child: Semantics(
              liveRegion: true,
              child: Text(
                pending != null ? 'Switching to $pending…' : _switchError!,
                style: theme.type.caption.copyWith(
                  color: pending != null
                      ? theme.colors.textMuted
                      : theme.colors.warningText,
                ),
              ),
            ),
          ),
      ],
    );
  }
}

Widget _unavailableDeviceWarning(BuildContext context, String message) {
  final theme = context.tp;
  return Container(
    width: double.infinity,
    padding: EdgeInsets.symmetric(
        horizontal: theme.space.base, vertical: theme.space.sm),
    decoration: BoxDecoration(
      color: theme.colors.warning.withValues(alpha: 0.16),
      borderRadius: BorderRadius.circular(theme.radii.lg),
    ),
    child: Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        TpIcon(TpIcons.warning, color: theme.colors.warning, size: 18),
        SizedBox(width: theme.space.sm),
        Flexible(
          child: Text(message,
              style:
                  theme.type.caption.copyWith(color: theme.colors.warningText)),
        ),
      ],
    ),
  );
}
