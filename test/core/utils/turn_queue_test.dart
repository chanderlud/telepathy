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

    test('leave the newest value, in whatever order the writes end', () async {
      /// Writes 3, 9 and 5, starts early after 9 and after 5, and ends the
      /// writes in the [order] given as places in the list of open ones.
      /// Returns how many are open then.
      Future<int> run(List<int> order) async {
        final TurnQueue turns = TurnQueue();
        final List<(int, Completer<void>)> open = <(int, Completer<void>)>[];
        int? stored;
        Future<void> store(int value) async {
          final Completer<void> disk = Completer<void>();
          open.add((value, disk));
          await disk.future;
          stored = value;
        }

        bool settled = false;
        unawaited(turns.add(() => store(3), repeatable: true));
        unawaited(turns.add(() => store(9), repeatable: true));
        await pumpEventQueue(times: 5);
        turns.startWaiting();
        unawaited(turns.add(() => store(5), repeatable: true));
        turns.startWaiting();
        unawaited(turns.settled.then((_) => settled = true));
        for (final int place in order) {
          open.removeAt(place).$2.complete();
          await pumpEventQueue(times: 5);
        }
        expect(settled, open.isEmpty, reason: 'after $order');
        if (open.isEmpty) expect(stored, 5, reason: 'after $order');
        return open.length;
      }

      int orders = 0;
      Future<void> tryAll(List<int> order) async {
        final int open = await run(order);
        if (open == 0) orders++;
        for (int place = 0; place < open; place++) {
          await tryAll(<int>[...order, place]);
        }
      }

      await tryAll(<int>[]);
      expect(orders, greaterThan(5));
    });

    testWidgets('do not hold up the rest when one never ends',
        (WidgetTester tester) async {
      // Made here, so that its timers follow the clock of the test.
      final TurnQueue turns = TurnQueue();
      final Completer<void> slow = Completer<void>();
      final Completer<void> hanging = Completer<void>();
      final List<Completer<void>> firstRuns = <Completer<void>>[slow, hanging];
      final List<String> stored = <String>[];
      Future<void> store(String value) async {
        if (firstRuns.isNotEmpty) await firstRuns.removeAt(0).future;
        stored.add(value);
      }

      unawaited(turns.add(() => store('a'), repeatable: true));
      unawaited(turns.add(() => store('b'), repeatable: true));
      await tester.pump();
      turns.startWaiting();
      int created = 0;
      unawaited(turns.add(() async => created++));
      unawaited(turns.add(() => store('c'), repeatable: true));
      slow.complete();
      await tester.pump();
      expect(stored, <String>['a']);

      await tester.pump(TurnQueue.maxEarlyWait);
      expect(stored, <String>['a', 'b', 'c']);
      expect(created, 1);

      // It ends after all, and what was stored since then is stored again.
      hanging.complete();
      await tester.pump();
      expect(stored, <String>['a', 'b', 'c', 'b', 'b', 'c']);
      expect(created, 1, reason: 'it is not repeatable');
    });

    test('report a failure only in their turn', () async {
      unawaited(turns.add(() => write('a'), repeatable: true));
      final Future<void> failing = turns
          .add<void>(() => throw StateError('disk full'), repeatable: true);
      await pumpEventQueue();

      turns.startWaiting();
      await pumpEventQueue();
      disk.complete();

      await expectLater(failing, throwsStateError);
    });
  });
}
