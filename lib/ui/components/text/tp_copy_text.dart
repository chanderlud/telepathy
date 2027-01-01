import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/overlay/tp_toast.dart';

/// Reports a clipboard write once, using Android's own confirmation from API 33.
Future<void> tpCopyText(
  BuildContext context,
  String text, {
  String success = 'Text copied',
  String failure = 'Could not copy text',
}) async {
  try {
    // Clipboard.setData uses an optional channel, so a missing implementation
    // looks like a successful write. Require a reply on the same channel.
    final platform = MethodChannel(
        SystemChannels.platform.name, SystemChannels.platform.codec);
    await platform.invokeMethod<void>('Clipboard.setData', {'text': text});
  } catch (_) {
    if (context.mounted) {
      TpToast.show(context, failure, tone: TpToastTone.danger);
    }
    return;
  }
  if (!kIsWeb && defaultTargetPlatform == TargetPlatform.android) {
    const channel = OptionalMethodChannel('telepathy/clipboard');
    try {
      if (await channel.invokeMethod<bool>('showsCopyFeedback') == true) return;
    } on PlatformException {
      // If the platform cannot tell us, show the in-app confirmation.
    }
  }
  if (context.mounted) TpToast.show(context, success);
}
