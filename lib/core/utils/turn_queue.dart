import 'dart:async';

/// Runs asynchronous operations one after the other, in the order they were
/// added. Use one for the callers of a resource that is read and replaced in
/// several steps, such as a stored setting whose writes can finish in any
/// order.
class TurnQueue {
  /// How long the queue waits for an operation that was started early, so that
  /// one which never ends does not hold up the rest for good.
  static const Duration maxEarlyWait = Duration(seconds: 5);

  Future<void> _last = Future<void>.value();

  /// The operations that have not finished, oldest first.
  final List<_Turn> _open = <_Turn>[];

  /// For each early run that outlasted [maxEarlyWait], the repeatable
  /// operations that ran since.
  final List<List<Future<Object?> Function()>> _ranPast =
      <List<Future<Object?> Function()>>[];

  /// Runs [operation] once every operation added before it has finished,
  /// whether it failed or not. The result or error goes to the caller. Only a
  /// [repeatable] operation can be started early by [startWaiting].
  Future<T> add<T>(Future<T> Function() operation, {bool repeatable = false}) {
    final _Turn turn = _Turn(repeatable ? operation : null);
    _open.add(turn);
    final Future<T> result = _last.then((_) async {
      turn.started = true;
      final Future<void>? early = turn.early;
      if (early != null) {
        await early.timeout(maxEarlyWait, onTimeout: () => _runPast(early));
      }
      if (repeatable) {
        for (final List<Future<Object?> Function()> operations in _ranPast) {
          operations.add(operation);
        }
      }
      return operation();
    });
    void end() => _open.remove(turn);
    _last = result.then<void>((_) => end(), onError: (Object _) => end());
    return result;
  }

  /// Lets the queue go on without [early]. If it ends after all, it may have
  /// undone what ran since, so that runs again.
  void _runPast(Future<void> early) {
    final List<Future<Object?> Function()> operations =
        <Future<Object?> Function()>[];
    _ranPast.add(operations);
    unawaited(early.then((_) {
      _ranPast.remove(operations);
      for (final Future<Object?> Function() operation in operations) {
        add(operation, repeatable: true).ignore();
      }
    }));
  }

  /// Completes once every operation added so far has finished.
  Future<void> get settled => _last;

  /// Starts the waiting operations at once, for an app that the system may end
  /// at any moment. Each runs again in its turn, because an operation before it
  /// may end after the early run. That turn waits for the early run, which could
  /// otherwise undo a later operation. Nothing passes an operation that is not
  /// repeatable.
  void startWaiting() {
    for (final _Turn turn in _open) {
      final Future<Object?> Function()? operation = turn.repeatable;
      if (operation == null) return;
      if (turn.started) continue;
      turn.started = true;
      turn.early = Future<Object?>.sync(operation)
          .then<void>((_) {}, onError: (Object _) {});
    }
  }
}

class _Turn {
  _Turn(this.repeatable);

  /// The operation, if it can run twice.
  final Future<Object?> Function()? repeatable;

  bool started = false;

  /// Completes when the early run has ended, if there was one.
  Future<void>? early;
}
