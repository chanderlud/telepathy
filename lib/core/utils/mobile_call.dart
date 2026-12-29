import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/console.dart';

/// The backend assigns a call ID only after the microphone can open. Native
/// actions need to identify their call before then, including during setup.
class MobileCall {
  static const _channel = MethodChannel('telepathy/call');
  static int _nextGeneration = 0;
  int? _generation;
  AppLifecycleListener? _listener;

  Future<void> start(Future<void> Function() hangUp) async {
    if (kIsWeb ||
        (defaultTargetPlatform != TargetPlatform.android &&
            defaultTargetPlatform != TargetPlatform.iOS)) {
      return;
    }

    if (_generation != null) {
      throw const DartError(message: 'There is a call already active');
    }
    final generation = _generation = ++_nextGeneration;
    _listener = AppLifecycleListener(onDetach: hangUp);
    _channel.setMethodCallHandler((call) async {
      if (call.method == 'hangUp' && call.arguments == _generation) {
        await hangUp();
      }
    });
    try {
      await _channel.invokeMethod<void>('start', generation);
    } on Exception catch (error) {
      if (_generation == generation) stop();
      DebugConsole.error('Could not start call audio: $error');
      throw const DartError(
        message: 'Could not start call audio. Open Telepathy and try again.',
      );
    }
  }

  void stop() {
    final generation = _generation;
    if (generation == null) return;
    _generation = null;
    _listener?.dispose();
    _listener = null;
    _channel.setMethodCallHandler(null);
    unawaited(_stop(generation));
  }

  Future<void> _stop(int generation) async {
    try {
      await _channel.invokeMethod<void>('stop', generation);
    } on Exception catch (error) {
      DebugConsole.error('Could not stop call audio: $error');
    }
  }
}

Future<void> requestCallNotifications() async {
  if (kIsWeb || defaultTargetPlatform != TargetPlatform.android) return;
  try {
    // Android permits a microphone service even when its notification is hidden.
    await Permission.notification.request();
  } on PlatformException catch (error) {
    DebugConsole.warn('Could not request call notifications: $error');
  }
}
