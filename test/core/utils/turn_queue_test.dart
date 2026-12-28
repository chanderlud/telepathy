import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/utils/turn_queue.dart';

void main() {
  test('operations run one at a time, in the order they were added', () async {
    final TurnQueue turns = TurnQueue();
    final List<String> log = <String>[];
    final Completer<void> first = Completer<void>();

    final Future<void> a = turns.add(() async {
      log.add('a starts');
      await first.future;
      log.add('a ends');
    });
    final Future<void> b = turns.add(() async => log.add('b'));
    final Future<void> c = turns.add(() async => log.add('c'));
    await pumpEventQueue();
    expect(log, <String>['a starts'], reason: 'b and c wait for a');

    first.complete();
    await Future.wait(<Future<void>>[a, b, c]);
    expect(log, <String>['a starts', 'a ends', 'b', 'c']);
  });

  test('an operation gives its result or its error to whoever added it',
      () async {
    final TurnQueue turns = TurnQueue();

    expect(await turns.add(() async => 42), 42);
    await expectLater(
        turns.add<void>(() async => throw StateError('disk full')),
        throwsStateError);
  });

  test('an operation that fails does not hold up the next one', () async {
    final TurnQueue turns = TurnQueue();
    final List<String> log = <String>[];

    final Future<void> failing = turns.add<void>(() async {
      log.add('fails');
      throw StateError('disk full');
    });
    final Future<int> next = turns.add(() async {
      log.add('next');
      return 7;
    });

    await expectLater(failing, throwsStateError);
    expect(await next, 7);
    expect(log, <String>['fails', 'next']);
  });

  test('an operation that throws before its first wait is reported the same',
      () async {
    final TurnQueue turns = TurnQueue();

    await expectLater(
        turns.add<void>(() => throw ArgumentError('no such file')),
        throwsArgumentError);
    expect(await turns.add(() async => 'still running'), 'still running');
  });
}
