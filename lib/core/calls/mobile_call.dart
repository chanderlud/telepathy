import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/logging/console.dart';

/// The backend assigns a call ID only after the microphone can open. Native
/// actions need to identify their call before then, including during setup.
class MobileCall {
  static const _channel = MethodChannel('telepathy/call');

  /// How long the system gets to bring up the service of a call.
  static const Duration startLimit = Duration(seconds: 10);
  static int _nextGeneration = 0;
  int? _generation;
  AppLifecycleListener? _listener;
  ({
    String name,
    bool room,
    bool muted,
    bool deafened,
    bool reconnecting,
    bool waiting
  })? _activity;
  int? _activityStartedAt;

  VoidCallback? onShowCall;

  bool get canPublishActivity =>
      !kIsWeb &&
      defaultTargetPlatform == TargetPlatform.iOS &&
      _generation != null &&
      _startStopped == null;

  /// Set while [start] waits for the system, and completed by [stop].
  Completer<void>? _startStopped;

  /// Returns whether the system now runs the call. It is false when the call
  /// was stopped while the system was still starting it.
  Future<bool> start(
    Future<void> Function() hangUp, {
    Future<void> Function(bool muted)? setMuted,
  }) async {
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
      if (call.arguments is! int ||
          call.arguments != generation ||
          _generation != generation) {
        return;
      }
      switch (call.method) {
        case 'hangUp':
          await hangUp();
        case 'showCall' when _activity != null:
          onShowCall?.call();
        case 'mute' || 'unmute' when _activity != null:
          await setMuted?.call(call.method == 'mute');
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

  void publishActivity({
    required String name,
    required bool room,
    required bool muted,
    required bool deafened,
    required bool reconnecting,
    required bool waiting,
  }) {
    if (!canPublishActivity) return;
    final activity = (
      name: name,
      room: room,
      muted: muted,
      deafened: deafened,
      reconnecting: reconnecting,
      waiting: waiting,
    );
    if (_activity == activity) return;
    _activity = activity;
    final startedAt =
        _activityStartedAt ??= DateTime.now().millisecondsSinceEpoch;
    unawaited(_publishActivity({
      'generation': _generation,
      'name': name,
      'room': room,
      'startedAt': startedAt,
      'muted': muted,
      'deafened': deafened,
      'reconnecting': reconnecting,
      'waiting': waiting,
    }));
  }

  Future<void> _publishActivity(Map<String, Object?> update) async {
    try {
      await _channel.invokeMethod<void>('activity', update);
    } on MissingPluginException {
      // Live Activities are optional.
    } on PlatformException catch (error) {
      DebugConsole.warn('Could not update call Live Activity: ${error.code}');
    }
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
    _activity = null;
    _activityStartedAt = null;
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
