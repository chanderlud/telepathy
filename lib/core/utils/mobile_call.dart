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

  /// How long the system gets to bring up the service of a call.
  static const Duration startLimit = Duration(seconds: 10);
  static int _nextGeneration = 0;
  int? _generation;
  AppLifecycleListener? _listener;

  /// Set while [start] waits for the system, and completed by [stop].
  Completer<void>? _startStopped;

  /// Returns whether the system now runs the call. It is false when the call
  /// was stopped while the system was still starting it.
  Future<bool> start(Future<void> Function() hangUp) async {
    if (kIsWeb ||
        (defaultTargetPlatform != TargetPlatform.android &&
            defaultTargetPlatform != TargetPlatform.iOS)) {
      return true;
    }

    if (_generation != null) {
      throw const DartError(message: 'There is a call already active');
    }
    final generation = _generation = ++_nextGeneration;
    final stopped = _startStopped = Completer<void>();
    _listener = AppLifecycleListener(onDetach: hangUp);
    _channel.setMethodCallHandler((call) async {
      if (call.method == 'hangUp' && call.arguments == _generation) {
        await hangUp();
      }
    });
    try {
      // An answer of the system that comes after the stop or the limit is
      // dropped, and the stop sent by then ends what it started.
      await Future.any([
        _channel.invokeMethod<void>('start', generation),
        stopped.future,
      ]).timeout(startLimit);
    } on Exception catch (error) {
      if (_generation == generation) stop();
      DebugConsole.error('Could not start call audio: $error');
      throw DartError(
        message: error is TimeoutException
            ? 'Call audio took too long to start. Try the call again.'
            : 'Could not start call audio. Open Telepathy and try again.',
      );
    }
    if (_generation != generation) return false;
    _startStopped = null;
    return true;
  }

  /// Stops a call that the system is still starting. One that runs stays
  /// until [stop].
  void cancelStart() {
    if (_startStopped != null) stop();
  }

  void stop() {
    final generation = _generation;
    if (generation == null) return;
    _generation = null;
    _startStopped?.complete();
    _startStopped = null;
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
