import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/turn_queue.dart';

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

  group('waiting operations that are started early', () {
    late TurnQueue turns;
    late List<String> log;
    late Map<String, Completer<void>> disk;

    /// Starts a write that ends when [end] is called for its value.
    Future<void> write(String value) async {
      log.add('$value starts');
      await (disk[value] = Completer<void>()).future;
      log.add('$value ends');
    }

    Future<void> end(String value) async {
      disk[value]!.complete();
      await pumpEventQueue();
    }

    setUp(() {
      turns = TurnQueue();
      log = <String>[];
      disk = <String, Completer<void>>{};
    });

    test('start in their order, and run once', () async {
      for (final String value in <String>['a', 'b', 'c']) {
        unawaited(turns.add(() => write(value), mayStartEarly: true));
      }
      await pumpEventQueue();
      expect(log, <String>['a starts']);

      turns.startWaiting();
      turns.startWaiting();
      expect(log, <String>['a starts', 'b starts', 'c starts']);

      for (final String value in <String>['a', 'b', 'c']) {
        await end(value);
      }
      await turns.settled;
      expect(log, <String>[
        'a starts',
        'b starts',
        'c starts',
        'a ends',
        'b ends',
        'c ends',
      ]);
    });

    test('hold up the operations after them until they have finished',
        () async {
      unawaited(turns.add(() => write('a'), mayStartEarly: true));
      unawaited(turns.add(() => write('b'), mayStartEarly: true));
      await pumpEventQueue();
      turns.startWaiting();
      unawaited(turns.add(() => write('c'), mayStartEarly: true));
      bool settled = false;
      unawaited(turns.settled.then((_) => settled = true));

      await end('a');
      expect(log, isNot(contains('c starts')));
      await end('b');
      expect(log.last, 'c starts');
      expect(settled, isFalse);

      await end('c');
      expect(settled, isTrue);
    });

    test('include the last one when an earlier one has already ended',
        () async {
      for (final String value in <String>['a', 'b', 'c']) {
        unawaited(turns.add(() => write(value), mayStartEarly: true));
      }
      await pumpEventQueue();
      await end('a');

      turns.startWaiting();
      expect(log, <String>['a starts', 'a ends', 'b starts', 'c starts']);

      await end('b');
      await end('c');
      await turns.settled;
    });

    test('are only those before one that has to wait', () async {
      unawaited(turns.add(() => write('a'), mayStartEarly: true));
      unawaited(turns.add(() => write('b'), mayStartEarly: true));
      unawaited(turns.add(() => write('delete')));
      unawaited(turns.add(() => write('c'), mayStartEarly: true));
      await pumpEventQueue();

      turns.startWaiting();
      expect(log, <String>['a starts', 'b starts']);

      await end('a');
      await end('b');
      expect(log.last, 'delete starts');
      turns.startWaiting();
      expect(log.last, 'delete starts', reason: 'it is still running');

      await end('delete');
      await end('c');
      await turns.settled;
    });

    test('report a failure only in their turn', () async {
      unawaited(turns.add(() => write('a'), mayStartEarly: true));
      final Future<void> failing = turns
          .add<void>(() => throw StateError('disk full'), mayStartEarly: true);
      await pumpEventQueue();

      turns.startWaiting();
      await pumpEventQueue();
      disk['a']!.complete();

      await expectLater(failing, throwsStateError);
    });
  });
}
