import 'package:flutter/foundation.dart';
import 'package:telepathy/core/rust/flutter/logging.dart' show FrontendLogLevel;
import 'package:telepathy/core/rust/types.dart' show DartError;

import 'console.dart';

/// Receives a frontend warning or error to keep in the trace file.
typedef FrontendLogSink = void Function(FrontendLogLevel level, String message);

/// What to log about [error]. A [DartError] prints only its type by itself.
String errorText(Object error) =>
    error is DartError ? error.message : error.toString();

/// The error handlers installed before keep running. Returns a function that
/// restores them.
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
    send(FrontendLogLevel.error, 'Uncaught error: ${errorText(error)}\n$stack');
    return previousPlatformError?.call(error, stack) ?? false;
  };

  return () {
    DebugConsole.sink = previousSink;
    FlutterError.onError = previousFlutterError;
    dispatcher.onError = previousPlatformError;
  };
}
