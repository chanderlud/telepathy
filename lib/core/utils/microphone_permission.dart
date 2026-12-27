import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/console.dart';

/// Asks for the microphone on Android and iOS, which must allow it before the
/// backend opens it. Throws a [DartError] when it is refused. A browser asks on
/// its own when the backend opens the microphone.
Future<void> requireMicrophonePermission() async {
  final bool isMobileApp = !kIsWeb &&
      (defaultTargetPlatform == TargetPlatform.android ||
          defaultTargetPlatform == TargetPlatform.iOS);
  if (!isMobileApp) {
    return;
  }

  final PermissionStatus status;
  try {
    status = await Permission.microphone.request();
  } on PlatformException catch (error) {
    DebugConsole.error('Could not ask for the microphone: $error');
    throw const DartError(message: 'Could not ask for the microphone.');
  }
  if (!status.isGranted) {
    DebugConsole.warn('Microphone permission not granted: ${status.name}');
    throw const DartError(
      message: 'Telepathy needs the microphone for calls. '
          'Allow it in the system settings and try again.',
    );
  }
}
