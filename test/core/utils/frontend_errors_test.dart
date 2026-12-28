import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/rust/flutter/logging.dart' show FrontendLogLevel;
import 'package:telepathy/core/rust/types.dart' show DartError;
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/frontend_errors.dart';

void main() {
  late List<(FrontendLogLevel, String)> recorded;
  late List<FlutterErrorDetails> previousFlutterErrors;
  late List<Object> previousPlatformErrors;
  late FlutterExceptionHandler? testFlutterError;
  late bool Function(Object, StackTrace)? testPlatformError;
  late void Function() restore;

  setUp(() {
    recorded = [];
    previousFlutterErrors = [];
    previousPlatformErrors = [];
    testFlutterError = FlutterError.onError;
    testPlatformError = PlatformDispatcher.instance.onError;
    // Stand-ins for the handlers the app had before reporting was installed.
    FlutterError.onError = previousFlutterErrors.add;
    PlatformDispatcher.instance.onError = (error, stack) {
      previousPlatformErrors.add(error);
      return true;
    };
    restore = reportFrontendErrorsTo(
        (level, message) => recorded.add((level, message)));
  });

  tearDown(() {
    restore();
    FlutterError.onError = testFlutterError;
    PlatformDispatcher.instance.onError = testPlatformError;
  });

  test(
      'a framework error reaches the trace with its stack and still reaches the previous handler',
      () {
    final stack = StackTrace.fromString(
        '#0      ContactTile.build (package:telepathy/widgets/contact_tile.dart:88:5)');
    final details = FlutterErrorDetails(
      exception: StateError('Zoë has no active video session'),
      stack: stack,
      library: 'widgets library',
      context: ErrorDescription('building ContactTile'),
    );

    FlutterError.reportError(details);

    expect(recorded, hasLength(1));
    final (level, message) = recorded.single;
    expect(level, FrontendLogLevel.error);
    expect(message, contains('Zoë has no active video session'));
    expect(message, contains('building ContactTile'));
    expect(message, contains('contact_tile.dart:88:5'));
    expect(previousFlutterErrors, [same(details)]);
  });

  test(
      'an uncaught asynchronous error reaches the trace and keeps the previous outcome',
      () {
    final error = ArgumentError('relay URL must not be empty');
    final stack = StackTrace.fromString(
        '#0      NetworkSettingsController.save (package:telepathy/controllers/network_settings_controller.dart:140:7)');

    final handled = PlatformDispatcher.instance.onError!(error, stack);

    expect(handled, isTrue);
    expect(previousPlatformErrors, [same(error)]);
    expect(recorded, hasLength(1));
    final (level, message) = recorded.single;
    expect(level, FrontendLogLevel.error);
    expect(message, contains('relay URL must not be empty'));
    expect(message, contains('network_settings_controller.dart:140:7'));
  });

  test('an uncaught backend error reaches the trace with its message', () {
    PlatformDispatcher.instance.onError!(
        const DartError(message: 'input device "USB Mic" is gone'),
        StackTrace.empty);

    expect(recorded.single.$2, contains('input device "USB Mic" is gone'));
  });

  test(
      'console warnings and errors reach the trace, other levels stay in the console',
      () {
    DebugConsole.log('rust: session connected');
    DebugConsole.info('loaded 3 contacts');
    DebugConsole.debug('overlay moved');
    DebugConsole.warn('invalid overlay config format: FormatException');
    DebugConsole.error('');

    expect(recorded, [
      (
        FrontendLogLevel.warning,
        'invalid overlay config format: FormatException'
      ),
      (FrontendLogLevel.error, ''),
    ]);
  });

  test('a failing sink does not turn an error into another one', () {
    restore();
    restore = reportFrontendErrorsTo(
        (_, __) => throw StateError('trace file is gone'));
    final details = FlutterErrorDetails(exception: Exception('overflow'));

    FlutterError.reportError(details);
    DebugConsole.warn('still logged in the console');

    expect(previousFlutterErrors, [same(details)]);
    expect(console.logs.last.message, 'still logged in the console');
  });

  test('restoring puts back the previous handlers', () {
    restore();
    restore = () {};

    FlutterError.reportError(FlutterErrorDetails(exception: Exception('late')));
    DebugConsole.warn('after restore');

    expect(recorded, isEmpty);
    expect(previousFlutterErrors, hasLength(1));
  });

  test('restoring puts back the handler of uncaught errors too', () {
    restore();
    restore = () {};

    final bool handled = PlatformDispatcher.instance.onError!(
        StateError('late'), StackTrace.empty);

    expect(handled, isTrue, reason: 'the stand-in handles every error');
    expect(previousPlatformErrors, hasLength(1));
    expect(recorded, isEmpty);
  });

  test('an uncaught error that nothing handled before stays unhandled', () {
    restore();
    PlatformDispatcher.instance.onError = null;
    restore = reportFrontendErrorsTo(
        (level, message) => recorded.add((level, message)));

    final bool handled = PlatformDispatcher.instance.onError!(
        StateError('device lost'), StackTrace.empty);

    expect(handled, isFalse,
        reason: 'the platform still treats the error as fatal');
    expect(recorded.single.$1, FrontendLogLevel.error);
    expect(recorded.single.$2, contains('device lost'));
  });
}
