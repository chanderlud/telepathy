import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/ui/ui.dart';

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
          // A contact's name has no limit, and the buttons must stay in reach.
          title: Text(
            'Accept call from ${contact.nickname()}?',
            maxLines: 3,
            overflow: TextOverflow.ellipsis,
          ),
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
