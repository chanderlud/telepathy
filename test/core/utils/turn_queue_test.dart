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

  group('waiting operations that are started early', () {
    late TurnQueue turns;
    late List<String> log;
    late Completer<void> disk;

    Future<void> write(String value) async {
      log.add('$value starts');
      await disk.future;
      log.add('$value ends');
    }

    setUp(() {
      turns = TurnQueue();
      log = <String>[];
      disk = Completer<void>();
    });

    test('run once more in their turn', () async {
      for (final String value in <String>['a', 'b']) {
        unawaited(turns.add(() => write(value), repeatable: true));
      }
      await pumpEventQueue();
      expect(log, <String>['a starts']);

      turns.startWaiting();
      turns.startWaiting();
      expect(log, <String>['a starts', 'b starts'], reason: 'once, not twice');

      disk.complete();
      await turns.settled;
      expect(log.where((String entry) => entry == 'b starts'), hasLength(2));
      expect(log.lastIndexOf('b starts'), greaterThan(log.indexOf('a ends')));
    });

    test('are only those before one that cannot run twice', () async {
      unawaited(turns.add(() => write('a'), repeatable: true));
      unawaited(turns.add(() => write('b'), repeatable: true));
      unawaited(turns.add(() => write('delete')));
      unawaited(turns.add(() => write('c'), repeatable: true));
      await pumpEventQueue();

      turns.startWaiting();
      expect(log, <String>['a starts', 'b starts']);

      disk.complete();
      await turns.settled;
      log.clear();
      disk = Completer<void>();
      unawaited(turns.add(() => write('delete')));
      unawaited(turns.add(() => write('c'), repeatable: true));
      await pumpEventQueue();
      turns.startWaiting();
      expect(log, <String>['delete starts']);
      disk.complete();
      await turns.settled;
    });

    test('report a failure only in their turn', () async {
      unawaited(turns.add(() => write('a'), repeatable: true));
      final Future<void> failing = turns.add<void>(
          () async => throw StateError('disk full'),
          repeatable: true);
      await pumpEventQueue();

      turns.startWaiting();
      await pumpEventQueue();
      disk.complete();

      await expectLater(failing, throwsStateError);
    });
  });
}
