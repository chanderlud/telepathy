import 'package:flutter/foundation.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:telepathy/core/rust/types.dart';

/// Asks for the microphone on Android and iOS, which must allow it before the
/// backend opens it. Returns at once when it is already allowed, and throws a
/// [DartError] when it is refused.
///
/// A browser asks when the backend opens the microphone, so asking here would
/// open it twice.
Future<void> requireMicrophonePermission() async {
  final bool isMobileApp = !kIsWeb &&
      (defaultTargetPlatform == TargetPlatform.android ||
          defaultTargetPlatform == TargetPlatform.iOS);
  if (!isMobileApp) {
    return;
  }

  final PermissionStatus status = await Permission.microphone.request();
  if (!status.isGranted) {
    throw const DartError(
      message: 'Telepathy needs the microphone for calls. '
          'Allow it in the system settings and try again.',
    );
  }
}
