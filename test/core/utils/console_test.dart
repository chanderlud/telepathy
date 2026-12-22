import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/utils/console.dart';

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
}
