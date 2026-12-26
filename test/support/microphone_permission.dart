import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:permission_handler/permission_handler.dart';

const MethodChannel _permissions =
    MethodChannel('flutter.baseflow.com/permissions/methods');

/// The platforms whose system asks for the microphone on the app's request.
const TargetPlatformVariant mobileApps =
    TargetPlatformVariant({TargetPlatform.android, TargetPlatform.iOS});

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
      requests += 1;
      if (failure case final PlatformException error) {
        throw error;
      }
      final PermissionStatus status = await answer;
      return {Permission.microphone.value: status.index};
    });
    addTearDown(() => messenger.setMockMethodCallHandler(_permissions, null));
  }
}
