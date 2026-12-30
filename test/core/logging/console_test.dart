import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/logging/console.dart';

void main() {
  test('the console keeps the newest entries in order', () {
    final Console console = Console();

    for (int index = 0; index <= Console.maxEntries; index++) {
      console.push('Session attempt $index', 'log');
    }

    expect(console.logs, hasLength(Console.maxEntries));
    expect(console.logs.first.message, 'Session attempt 1');
    expect(console.logs.last.message, 'Session attempt ${Console.maxEntries}');
  });

  test('an entry at the length limit is kept whole', () {
    final Console console = Console();
    final String message = 'ü' * Console.maxEntryLength;

    console.push(message, 'error');

    expect(console.logs.single.message, message);
  });

  test('a longer entry is cut without splitting a character', () {
    final Console console = Console();
    final String kept = 'x' * (Console.maxEntryLength - 1);

    console.push('$kept📞 and the rest of the error', 'error');

    final String entry = console.logs.single.message;
    expect(entry.length, kept.length,
        reason: 'the emoji starts inside the limit and ends past it');
    expect(entry == kept, isTrue);
  });

  test('every kind of message is kept under its type', () {
    final List<Log> before = List<Log>.of(console.logs);
    addTearDown(() => console.logs = before);
    console.logs = <Log>[];

    DebugConsole.log('relay connected');
    DebugConsole.info('profile loaded');
    DebugConsole.debug('AudioDevices created');
    DebugConsole.warn('contact is null');
    DebugConsole.error('Failed to save an attachment');

    expect(<(String, String)>[
      for (final Log log in console.logs) (log.type, log.message)
    ], <(String, String)>[
      ('log', 'relay connected'),
      ('info', 'profile loaded'),
      ('debug', 'AudioDevices created'),
      ('warning', 'contact is null'),
      ('error', 'Failed to save an attachment'),
    ]);
  });

  test('a search finds entries whatever their case, and no search finds all',
      () {
    final Console console = Console()
      ..push('Session with Zoë CONNECTED', 'log')
      ..push('relay timeout', 'warning')
      ..push('session ended', 'log');

    expect(console.getLogs(null), hasLength(3));
    expect(console.getLogs('SESSION').map((Log log) => log.message),
        <String>['Session with Zoë CONNECTED', 'session ended']);
    expect(console.getLogs('zoë connected'), hasLength(1));
    expect(console.getLogs('microphone'), isEmpty);
  });
}
