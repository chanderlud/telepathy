/// Runs asynchronous operations one after the other, in the order they were
/// added. Use one for the callers of a resource that is read and replaced in
/// several steps, such as a stored setting whose writes can finish in any
/// order.
class TurnQueue {
  Future<void> _last = Future<void>.value();

  /// Runs [operation] once every operation added before it has finished,
  /// whether it failed or not. The result or error goes to the caller.
  Future<T> add<T>(Future<T> Function() operation) {
    final Future<T> result = _last.then((_) => operation());
    _last = result.then<void>((_) {}, onError: (Object _) {});
    return result;
  }

  /// Completes once every operation added so far has finished.
  Future<void> get settled => _last;
}
