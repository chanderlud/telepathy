import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/logging/frontend_errors.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/dialogs.dart';

class NoiseSuppressionSelect extends StatelessWidget {
  const NoiseSuppressionSelect({super.key});

  Future<void> _select(BuildContext context, String value) async {
    try {
      await context.read<AudioSettingsController>().selectNoiseSuppression(
            value == 'Off' ? null : value,
            context.read<Telepathy>(),
          );
    } catch (error) {
      DebugConsole.error('Could not use the noise suppression model $value: '
          '${errorText(error)}');
      if (!context.mounted) return;
      showErrorDialog(
        context,
        'Could Not Use Noise Suppression Model',
        error is DartError ? error.message : 'The model could not be loaded.',
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final (enabled, model, changing) = context.select(
      (AudioSettingsController settings) => (
        settings.useDenoise,
        settings.denoiseModel,
        settings.changingNoiseSuppression,
      ),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        TpSelect<String>(
          label: 'Noise Suppression',
          items: const [
            TpSelectItem(value: 'Off', label: 'Off'),
            TpSelectItem(value: 'Vanilla', label: 'Vanilla'),
            TpSelectItem(value: 'Hogwash', label: 'Hogwash'),
          ],
          value: enabled ? (model ?? 'Vanilla') : 'Off',
          enabled: !changing,
          showSelectionImmediately: false,
          onSelected: (value) => unawaited(_select(context, value)),
        ),
        if (changing)
          Padding(
            padding: EdgeInsets.only(top: theme.space.sm),
            child: Semantics(
              liveRegion: true,
              child: Text(
                'Applying noise suppression…',
                style:
                    theme.type.caption.copyWith(color: theme.colors.textMuted),
              ),
            ),
          ),
      ],
    );
  }
}
