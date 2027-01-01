import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:permission_handler/permission_handler.dart';

const MethodChannel _permissions =
    MethodChannel('flutter.baseflow.com/permissions/methods');

/// Implemented by MainFlutterWindow on macOS.
const MethodChannel _macMicrophone = MethodChannel('telepathy/microphone');

/// The platforms whose system asks for the microphone on the app's request.
const TargetPlatformVariant askingPlatforms = TargetPlatformVariant({
  TargetPlatform.android,
  TargetPlatform.iOS,
  TargetPlatform.macOS,
});

/// Stands in for the system's microphone dialog, which a test cannot open.
class FakeMicrophonePermission {
  FakeMicrophonePermission([this.answer = PermissionStatus.granted]);

  /// What the user chooses, or a future that keeps the dialog open.
  FutureOr<PermissionStatus> answer;
  int requests = 0;

  /// Fails the request, as the plugin does when the app has no activity to ask
  /// from.
  PlatformException? failure;

  void install() {
    final messenger =
        TestWidgetsFlutterBinding.ensureInitialized().defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(_permissions, (MethodCall call) async {
      expectSync(call.method, 'requestPermissions');
      expectSync(call.arguments, [Permission.microphone.value]);
      final PermissionStatus status = await _ask();
      return {Permission.microphone.value: status.index};
    });
    messenger.setMockMethodCallHandler(_macMicrophone, (MethodCall call) async {
      expectSync(call.method, 'request');
      return (await _ask()).isGranted;
    });
    addTearDown(() {
      messenger.setMockMethodCallHandler(_permissions, null);
      messenger.setMockMethodCallHandler(_macMicrophone, null);
    });
  }

  Future<PermissionStatus> _ask() async {
    requests += 1;
    if (failure case final PlatformException error) {
      throw error;
    }
    return await answer;
  }
}
