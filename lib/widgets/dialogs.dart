import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/ui/ui.dart';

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
    if (context.mounted) showErrorDialog(context, title, error.message);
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

Future<bool> unsavedConfirmation(BuildContext context) async {
  return confirm(
    context,
    title: 'Unsaved Changes',
    message: 'You have unsaved changes. Are you sure you want to leave?',
    action: 'Leave',
  );
}

/// Asks before going on with [action]. Returns false when the user cancels or
/// dismisses the question.
Future<bool> confirm(
  BuildContext context, {
  required String title,
  required String message,
  required String action,
  TpButtonVariant variant = TpButtonVariant.primary,
}) async {
  final bool? result = await showTpDialog<bool>(
    context: context,
    builder: (BuildContext dialogContext) {
      return TpDialog(
        title: Text(title),
        content: Text(message),
        actions: [
          TpButton(
            label: 'Cancel',
            variant: TpButtonVariant.ghost,
            onPressed: () => Navigator.of(dialogContext).pop(false),
          ),
          TpButton(
            label: action,
            variant: variant,
            onPressed: () => Navigator.of(dialogContext).pop(true),
          ),
        ],
      );
    },
  );

  return result ?? false;
}
