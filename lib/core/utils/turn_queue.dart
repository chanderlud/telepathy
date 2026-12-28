import 'dart:collection';

/// Runs asynchronous operations one after the other, in the order they were
/// added. Use one for the callers of a resource that is read and replaced in
/// several steps, such as a stored setting whose writes can finish in any
/// order.
class TurnQueue {
  Future<void> _last = Future<void>.value();

  /// For each operation that has not finished, oldest first, what starts it
  /// early. Null for one that has to wait for its turn.
  final Queue<void Function()?> _open = Queue<void Function()?>();

  /// Runs [operation] once every operation added before it has finished,
  /// whether it failed or not. The result or error goes to the caller.
  ///
  /// With [mayStartEarly], [startWaiting] can start it before the ones ahead
  /// have finished. That is safe only for a single write, to a store that
  /// carries out writes in the order it gets them.
  Future<T> add<T>(Future<T> Function() operation,
      {bool mayStartEarly = false}) {
    late final Future<T> run = Future<T>.sync(operation);
    _open.add(mayStartEarly ? () => run.ignore() : null);
    final Future<T> result = _last.then((_) => run);
    void end() => _open.removeFirst();
    _last = result.then<void>((_) => end(), onError: (Object _) => end());
    return result;
  }

  /// Completes once every operation added so far has finished.
  Future<void> get settled => _last;

  /// Starts the waiting operations at once and in their order, for an app that
  /// the system may end at any moment. It stops at the first one that has to
  /// wait for its turn.
  void startWaiting() {
    for (final void Function()? start in _open) {
      if (start == null) return;
      start();
    }
  }
}
