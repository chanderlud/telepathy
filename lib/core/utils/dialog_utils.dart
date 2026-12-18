import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/update_checker.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:url_launcher/url_launcher.dart';

/// Shows an error modal.
void showErrorDialog(BuildContext context, String title, String errorMessage) {
  unawaited(showTpDialog<void>(
    context: context,
    builder: (BuildContext dialogContext) {
      return TpDialog(
        title: Text(title),
        content: Text(errorMessage),
        actions: <Widget>[
          TpButton(
            label: 'Close',
            onPressed: () => Navigator.of(dialogContext).pop(),
          ),
        ],
      );
    },
  ));
}

/// Reports an error from [call] if the caller's context is still mounted.
Future<void> reportBackendError(
  BuildContext context,
  String title,
  Future<void> Function() call,
) async {
  try {
    await call();
  } on DartError catch (error) {
    if (context.mounted) {
      showErrorDialog(context, title, error.message);
    }
  }
}

/// Tells the user that secure storage was unavailable at startup, so the
/// profiles, contacts, and rooms of this session will not be saved.
Future<void> showSessionOnlyProfilesDialog(BuildContext context) {
  return showTpDialog<void>(
    context: context,
    builder: (BuildContext dialogContext) {
      return TpDialog(
        title: const Text("Profiles Won't Be Saved"),
        content: const Text(
          "Telepathy couldn't open the system's secure storage, so it "
          'started with a temporary profile. Profiles, contacts, and rooms '
          'you add will be lost when you quit.',
        ),
        actions: <Widget>[
          TpButton(
            label: 'OK',
            onPressed: () => Navigator.of(dialogContext).pop(),
          ),
        ],
      );
    },
  );
}

Future<void> showUpdateAvailableDialog(
  BuildContext context,
  AvailableUpdate update,
) {
  return showTpDialog<void>(
    context: context,
    builder: (BuildContext dialogContext) {
      return TpDialog(
        title: const Text('Update Available'),
        content: Text(
          'Telepathy ${update.version} is available. '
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
                  update.releaseUrl,
                  mode: LaunchMode.externalApplication,
                );
                if (launched) {
                  return;
                }
                DebugConsole.warn(
                  'Could not open release URL: ${update.releaseUrl}',
                );
              } catch (error) {
                DebugConsole.warn(
                  'Could not open release URL ${update.releaseUrl}: $error',
                );
              }
            },
          ),
        ],
      );
    },
  );
}

/// Prompts the user to accept an incoming call.
Future<bool> acceptCallPrompt(
  BuildContext context,
  Contact contact,
  Future<void> cancellation,
) async {
  const timeout = Duration(seconds: 10);

  if (!context.mounted) {
    return false;
  }

  Timer? timeoutTimer;
  bool dialogOpen = true;
  final navigator = Navigator.of(context, rootNavigator: true);
  final themes = InheritedTheme.capture(from: context, to: navigator.context);
  late final TpDialogRoute<bool> promptRoute;

  void closePrompt(bool result) {
    if (!dialogOpen) {
      return;
    }

    dialogOpen = false;
    timeoutTimer?.cancel();
    navigator.removeRoute(promptRoute, result);
  }

  try {
    promptRoute = TpDialogRoute<bool>(
      context: context,
      barrierDismissible: false,
      builder: (BuildContext dialogContext) {
        timeoutTimer = Timer(timeout, () => closePrompt(false));
        unawaited(cancellation.then((_) {
          if (dialogContext.mounted) {
            closePrompt(false);
          }
        }));

        return TpDialog(
          title: Text('Accept call from ${contact.nickname()}?'),
          actions: <Widget>[
            TpButton(
              label: 'Deny',
              variant: TpButtonVariant.ghost,
              onPressed: () => closePrompt(false),
            ),
            TpButton(
              label: 'Accept',
              onPressed: () => closePrompt(true),
            ),
          ],
        );
      },
      themes: themes,
    );
    bool? result = await navigator.push(promptRoute);

    return result ?? false;
  } finally {
    dialogOpen = false;
    timeoutTimer?.cancel();
  }
}

/// Confirms leaving a page with unsaved changes.
Future<bool> unsavedConfirmation(BuildContext context) async {
  bool? result = await showTpDialog<bool>(
    context: context,
    builder: (BuildContext dialogContext) {
      return TpDialog(
        title: const Text('Unsaved Changes'),
        content: const Text(
            'You have unsaved changes. Are you sure you want to leave?'),
        actions: [
          TpButton(
            label: 'Cancel',
            variant: TpButtonVariant.ghost,
            onPressed: () => Navigator.of(dialogContext).pop(false),
          ),
          TpButton(
            label: 'Leave',
            onPressed: () => Navigator.of(dialogContext).pop(true),
          ),
        ],
      );
    },
  );

  return result ?? false;
}
