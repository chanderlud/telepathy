import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/constants/audio_constants.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/ui/ui.dart';

class AudioCodecSettings extends StatefulWidget {
  const AudioCodecSettings({super.key});

  @override
  State<AudioCodecSettings> createState() => _AudioCodecSettingsState();
}

class _AudioCodecSettingsState extends State<AudioCodecSettings> {
  int? _effort;
  double? _bits;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final inRoom = context.select((StateController state) =>
        state.activeRoom != null || state.pendingRoom != null);
    final settings = context.watch<NetworkSettingsController>();
    final config = settings.codecConfig;
    final double residualBits =
        _bits ?? config.residualBits.clamp(minResidualBits, maxResidualBits);
    final String residualBitsLabel = residualBits.toStringAsFixed(1);
    final int vbrEffort =
        _effort ?? config.vbrEffort.clamp(0, maxVbrEffort).toInt();

    void update({
      bool? enabled,
      bool? vbr,
      double? residualBits,
      int? vbrEffort,
    }) {
      unawaited(settings.updateCodec(
        enabled: enabled,
        vbr: vbr,
        residualBits: residualBits,
        vbrEffort: vbrEffort,
      ));
      context.read<Telepathy>().setCodecConfig(config: settings.codecConfig);
    }

    final String vbrEffortLabel = switch (vbrEffort) {
      0 => 'Off',
      recommendedVbrEffort => '$vbrEffort (Recommended)',
      _ => '$vbrEffort',
    };

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _labelledRow(
          context,
          'Enable Codec',
          TpSwitch(
            value: config.enabled,
            semanticLabel: 'Enable Codec',
            onChanged: (enabled) => update(enabled: enabled),
          ),
        ),
        Text(
          inRoom
              ? 'Room calls use a fixed compression format. Codec and bitrate '
                  'preferences apply to direct calls and sound tests.'
              : 'Direct calls use compression if either person enables it. '
                  'The lower residual bits setting controls audio quality and bandwidth.',
          style: theme.type.body.copyWith(color: theme.colors.textMuted),
        ),
        if (config.enabled) ...[
          SizedBox(height: theme.space.lg),
          _labelledRow(
            context,
            'Variable Bitrate (VBR)',
            TpSwitch(
              value: config.vbr,
              semanticLabel: 'Variable Bitrate (VBR)',
              onChanged: (vbr) => update(vbr: vbr),
            ),
          ),
          if (config.vbr) ...[
            SizedBox(height: theme.space.lg),
            _labelledRow(
              context,
              'VBR Effort',
              Text(vbrEffortLabel, style: theme.type.large),
            ),
            if (maxVbrEffort > 0)
              TpSlider(
                min: 0,
                max: maxVbrEffort.toDouble(),
                divisions: maxVbrEffort,
                value: vbrEffort.toDouble(),
                label: vbrEffortLabel,
                semanticLabel: 'VBR Effort',
                onChanged: (value) => setState(() => _effort = value.round()),
                onChangeEnd: (_) {
                  final effort = _effort;
                  if (effort == null) return;
                  setState(() => _effort = null);
                  if (effort != config.vbrEffort) update(vbrEffort: effort);
                },
              ),
          ],
          SizedBox(height: theme.space.lg),
          _labelledRow(
            context,
            'Residual Bits',
            Text(residualBitsLabel, style: theme.type.large),
          ),
          TpSlider(
            min: minResidualBits,
            max: maxResidualBits,
            value: residualBits,
            label: residualBitsLabel,
            semanticLabel: 'Residual Bits',
            onChanged: (value) {
              final bits = (value * 10).round() / 10;
              if (bits != _bits) setState(() => _bits = bits);
            },
            onChangeEnd: (_) {
              final bits = _bits;
              if (bits == null) return;
              setState(() => _bits = null);
              if (bits != config.residualBits) update(residualBits: bits);
            },
          ),
        ],
      ],
    );
  }
}

Widget _labelledRow(BuildContext context, String label, Widget trailing) {
  return Row(
    children: [
      Expanded(child: Text(label, style: context.tp.type.label)),
      trailing,
    ],
  );
}
