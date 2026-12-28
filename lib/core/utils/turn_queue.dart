/// Runs asynchronous operations one after the other, in the order they were
/// added. Use one for the callers of a resource that is read and replaced in
/// several steps, such as a stored setting whose writes can finish in any
/// order.
class TurnQueue {
  Future<void> _last = Future<void>.value();

  /// The operations that have not finished, oldest first.
  final List<_Turn> _open = <_Turn>[];

  /// Runs [operation] once every operation added before it has finished,
  /// whether it failed or not. The result or error goes to the caller. Only a
  /// [repeatable] operation can be started early by [startWaiting].
  Future<T> add<T>(Future<T> Function() operation, {bool repeatable = false}) {
    final _Turn turn = _Turn(repeatable ? operation : null);
    _open.add(turn);
    final Future<T> result = _last.then((_) {
      turn.started = true;
      return operation();
    });
    void end() => _open.remove(turn);
    _last = result.then<void>((_) => end(), onError: (Object _) => end());
    return result;
  }

  /// Completes once every operation added so far has finished.
  Future<void> get settled => _last;

  /// Starts the waiting operations at once, for an app that the system may end
  /// at any moment. Each runs again in its turn, because an operation before it
  /// may end after the early run. Nothing passes an operation that is not
  /// repeatable.
  void startWaiting() {
    for (final _Turn turn in _open) {
      final Future<Object?> Function()? operation = turn.repeatable;
      if (operation == null) return;
      if (turn.started) continue;
      turn.started = true;
      operation().ignore();
    }
  }
}

class _Turn {
  _Turn(this.repeatable);

  /// The operation, if it can run twice.
  final Future<Object?> Function()? repeatable;

  bool started = false;
}
