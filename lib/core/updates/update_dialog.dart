import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/updates/update_checker.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:url_launcher/url_launcher.dart';

Future<void> showUpdateAvailableDialog(
  BuildContext context,
  String version,
) {
  return showTpDialog<void>(
    context: context,
    builder: (BuildContext dialogContext) {
      return TpDialog(
        title: const Text('Update Available'),
        content: Text(
          'Telepathy $version is available. '
          'Open the release page to download it.',
        ),
        actions: <Widget>[
          TpButton(
            label: 'Later',
            variant: TpButtonVariant.ghost,
            onPressed: () => Navigator.of(dialogContext).pop(),
          ),
          TpButton(
            label: 'View Release',
            onPressed: () async {
              Navigator.of(dialogContext).pop();
              try {
                final launched = await launchUrl(
                  UpdateChecker.releasePage,
                  mode: LaunchMode.externalApplication,
                );
                if (launched) {
                  return;
                }
                DebugConsole.warn('Could not open the release page');
              } catch (error) {
                DebugConsole.warn('Could not open the release page: $error');
              }
            },
          ),
        ],
      );
    },
  );
}
