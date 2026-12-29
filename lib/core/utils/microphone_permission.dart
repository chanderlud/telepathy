import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/console.dart';

/// Implemented by MainFlutterWindow. permission_handler does not support macOS.
const MethodChannel _macMicrophone = MethodChannel('telepathy/microphone');

/// Asks for the microphone on Android, iOS and macOS before the backend opens it.
/// Throws a [DartError] when it is refused. On macOS the backend could not hang up
/// while the system asks, because opening the microphone waits for the answer. A
/// browser asks on its own when the backend opens the microphone.
Future<void> requireMicrophonePermission() async {
  if (kIsWeb) return;

  final bool granted;
  try {
    granted = switch (defaultTargetPlatform) {
      TargetPlatform.android ||
      TargetPlatform.iOS =>
        await Permission.microphone.request().isGranted,
      TargetPlatform.macOS =>
        await _macMicrophone.invokeMethod<bool>('request') ?? false,
      _ => true,
    };
  } on PlatformException catch (error) {
    DebugConsole.error('Could not ask for the microphone: $error');
    throw const DartError(message: 'Could not ask for the microphone.');
  }
  if (!granted) {
    DebugConsole.warn('Microphone permission not granted');
    throw const DartError(
      message: 'Telepathy needs the microphone for calls. '
          'Allow it in the system settings and try again.',
    );
  }
}
