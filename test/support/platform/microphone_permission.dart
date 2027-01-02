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

/// The platforms on which a call runs a service or an audio session of the
/// system.
const TargetPlatformVariant mobileApps = TargetPlatformVariant({
  TargetPlatform.android,
  TargetPlatform.iOS,
});

/// Stands in for the system's microphone dialog, which a test cannot open.
class FakeMicrophonePermission {
  FakeMicrophonePermission([this.answer = PermissionStatus.granted]);

  /// What the user chooses, or a future that keeps the dialog open.
  FutureOr<PermissionStatus> answer;
  int requests = 0;
  int notificationRequests = 0;
  FutureOr<PermissionStatus> notifications = PermissionStatus.denied;

  /// Fails the question for notifications.
  PlatformException? notificationFailure;
  final List<MethodCall> calls = [];
  Future<void>? start;
  Exception? activityFailure;
  static const _channel = MethodChannel('telepathy/call');

  Future<void> hangUp(int generation) => _deliver('hangUp', generation);

  Future<void> showCall(int generation) => _deliver('showCall', generation);

  Future<void> setMuted(int generation, bool muted) =>
      _deliver(muted ? 'mute' : 'unmute', generation);

  Future<void> _deliver(String method, int generation) async {
    await TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .handlePlatformMessage(
      _channel.name,
      _channel.codec.encodeMethodCall(MethodCall(method, generation)),
      null,
    );
  }

  /// Fails the request, as the plugin does when the app has no activity to ask
  /// from.
  PlatformException? failure;

  void install() {
    final messenger =
        TestWidgetsFlutterBinding.ensureInitialized().defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(_permissions, (MethodCall call) async {
      expectSync(call.method, 'requestPermissions');
      if ((call.arguments as List).single == Permission.notification.value) {
        notificationRequests++;
        if (notificationFailure case final PlatformException error) {
          throw error;
        }
        return {Permission.notification.value: (await notifications).index};
      }
      expectSync(call.arguments, [Permission.microphone.value]);
      final PermissionStatus status = await _ask();
      return {Permission.microphone.value: status.index};
    });
    messenger.setMockMethodCallHandler(_macMicrophone, (MethodCall call) async {
      expectSync(call.method, 'request');
      return (await _ask()).isGranted;
    });
    messenger.setMockMethodCallHandler(_channel, (call) async {
      calls.add(call);
      if (call.method == 'start') await start;
      if (activityFailure case final Exception e
          when call.method == 'activity') {
        throw e;
      }
      return null;
    });
    addTearDown(() {
      messenger.setMockMethodCallHandler(_permissions, null);
      messenger.setMockMethodCallHandler(_macMicrophone, null);
      messenger.setMockMethodCallHandler(_channel, null);
      _channel.setMethodCallHandler(null);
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
