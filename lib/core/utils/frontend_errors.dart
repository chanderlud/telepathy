import 'package:flutter/foundation.dart';
import 'package:telepathy/core/rust/flutter/logging.dart' show FrontendLogLevel;

import 'console.dart';

/// Receives a frontend warning or error to keep in the trace file.
typedef FrontendLogSink = void Function(FrontendLogLevel level, String message);

/// Sends Flutter framework errors, uncaught asynchronous errors, and
/// [DebugConsole] warnings and errors to [sink]. The handlers installed
/// before keep running. Returns a function that restores them.
void Function() reportFrontendErrorsTo(FrontendLogSink sink) {
  void send(FrontendLogLevel level, String message) {
    try {
      sink(level, message);
    } catch (_) {
      // Reporting must never turn one error into another.
    }
  }

  final previousSink = DebugConsole.sink;
  DebugConsole.sink = send;

  final previousFlutterError = FlutterError.onError;
  FlutterError.onError = (FlutterErrorDetails details) {
    send(FrontendLogLevel.error, details.toString());
    previousFlutterError?.call(details);
  };

  final dispatcher = PlatformDispatcher.instance;
  final previousPlatformError = dispatcher.onError;
  dispatcher.onError = (Object error, StackTrace stack) {
    send(FrontendLogLevel.error, 'Uncaught error: $error\n$stack');
    return previousPlatformError?.call(error, stack) ?? false;
  };

  return () {
    DebugConsole.sink = previousSink;
    FlutterError.onError = previousFlutterError;
    dispatcher.onError = previousPlatformError;
  };
}
