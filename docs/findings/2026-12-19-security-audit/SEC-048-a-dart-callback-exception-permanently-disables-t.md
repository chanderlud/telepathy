# SEC-048 — A Dart callback exception permanently disables the Flutter frontend's only observation dispatcher

**Final status (2026-12-22): fixed.** A Dart exception is logged and later events still arrive. One in the accept prompt declines the call. Branch: `security-4-admission`. Regression test: `observations after a throwing callback still arrive, in order` in `test/core/frontend_callbacks_test.dart`, `test_a_call_whose_prompt_fails_to_open_is_declined` in `system-tests/browser/test_browser_calls.py`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: Requires a Dart callback to throw. The current UI callbacks are defensive and no peer-controlled trigger was demonstrated, so the precondition is an uncommon frontend bug or plugin exception on the user's own device.; impact medium: Once triggered, the device's frontend silently stops receiving every observation for the rest of the process lifetime: session statuses, call-state transitions (including remote hangup), manager states and incoming chat messages, which are lost rather than delayed. The core keeps running and no secret or integrity boundary is crossed, so the blast radius is one device's view of its own core.) |
| Confidence | high: Reproduced end to end on the production path with a real Telepathy over FFI and a throwing Dart callback; every trace line verified against the worktree, and the bridge's exception mapping confirmed both in the committed glue and at the panic location of the red run. |
| Fingerprint | `flutter/frontend-events-callback-panic-stops-dispatcher` |
| Review chain | found by Kimi k3.1-pro (h52-callbacks) → reproduced by GLM 5.4 (v75) → final check by Kimi k3.1-pro (f165) |
| Coverage units | `rust%2Ftelepathy-core%2Fsrc%2Fflutter%2Fcallbacks.rs%23Dart%20callback%20exception%20propagation%20into%20FrontendEvents :: a%20Dart%20callback%20that%20throws%20inside%20the%20single%20frontend%20dispatcher%3A%20whether%20the%20Rust%20future%20panics%20or%20the%20observation%20is%20dropped%2C%20and%20what%20later%20observations%20lose` |

## Where the defect is

**Root cause.** FrontendEvents::dispatch polls each callback future inline (invoke at the first poll, later polls through in_flight.next()) without catching unwinds, start takes the single dispatcher out of unstarted once, and spawn_task discards its JoinHandle, so a panic inside any callback future, which is exactly what the bridge produces for a Dart exception, terminates the only dispatcher with no supervisor or restart. send and flush_invocations assume the dispatcher outlives every handle and discard send errors, and the emit_and_wait callers accept any resolution as an answer.

**Intended behaviour.** A Dart callback exception is contained to that one observation: the dispatcher logs it and keeps delivering later observations to the frontend, emit_and_wait waiters resolve, and FrontendEvents never loses its only dispatcher while a handle lives.

### Trace
- **entrypoint** `rust/telepathy-core/src/flutter/callbacks.rs` (20) — A frontend observation becomes the future of the Dart callback: session_status returns notify(...), and the same wrappers serve call_state (line 24), manager_state (line 32) and message_received (line 56). Whatever the Dart closure does with peer- or state-driven data happens inside this future.
- **propagation** `rust/telepathy-core/src/flutter.rs` (363) — The wrapper locks the callback and awaits its DartFnFuture directly; the callback contract carries no Result, so a Dart exception cannot be handled here.
- **propagation** `rust/telepathy-core/src/frb_generated.rs` (6071) — The bridge's generated wrapper decodes Dart's reply: the AnyhowException the Dart side sends for a thrown closure becomes expect("Dart throws exception but Rust side assume it is not failable"), a panic inside the future being polled. This is the line the red run's panic points at.
- **propagation** `rust/telepathy-core/src/internal/frontend_events.rs` (301) — deliver(invoke(&*callbacks, observation), ...) builds the delivery; its first poll (line 320) posts the call to Dart and parks the pending delivery in in_flight.
- **sink** `rust/telepathy-core/src/internal/frontend_events.rs` (332) — in_flight.next() polls the delivery once Dart's error reply arrives; the panic unwinds out of dispatch and ends the only dispatcher task. Its future drops the channel receiver, so every later send fails and is discarded.

### Evidence
- `rust/telepathy-core/src/internal/frontend_events.rs` (186) — start takes the dispatcher out of unstarted and spawns it once; nothing ever replaces it.
- `rust/telepathy-core/src/internal/frontend_events.rs` (194) — spawn_task(dispatcher) discards the JoinHandle, so no supervisor observes the panic.
- `rust/telepathy-core/src/internal/frontend_events.rs` (320) — The first inline poll of the delivery, with no unwind guard.
- `rust/telepathy-core/src/internal/frontend_events.rs` (178) — send discards its result, which is the error returned once the dispatcher's receiver has been dropped.
- `rust/telepathy-core/src/internal/frontend_events.rs` (163) — flush_invocations skips the wait when the flush cannot be sent, so it returns immediately after the dispatcher died.
- `rust/telepathy-core/src/internal/frontend_events.rs` (139) — emit_and_wait hands out the oneshot receiver; dropping the rejected Dispatch::Deliver drops its sender, so the waiter resolves with Err rather than hanging.
- `rust/telepathy-core/src/internal/session/connect.rs` (293) — The dial's `_ = answered => {}` accepts any resolution, so the dial proceeds without the frontend ever seeing Connecting.
- `rust/telepathy-core/src/internal/runtime/endpoint.rs` (34) — Manager endpoint setup likewise treats the Starting waiter's Err as an answer and proceeds.
- `rust/telepathy-core/src/internal/runtime/mod.rs` (29) — spawn_task delegates to flutter_rust_bridge::spawn (a tokio spawn on the bridge runtime) with no panic recovery.
- `rust/telepathy-core/src/frb_generated.rs` (6071) — The expect that converts Dart's error reply into the panic observed in the red run.
- `lib/core/rust/frb_generated.dart` (4001) — The Dart wrapper catches the closure's exception (catch (e, s) { rawError = Box(AnyhowException(...)) }) and replies with it, so nothing surfaces as an uncaught Dart error either.
- `lib/main.dart` (258) — Production wiring: the app hands its own controllers' methods (managerActive: stateController.setSessionManager, and the other eight) to the core as these callbacks.
- `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (325) — drain emits ManagerState::Stopped on shutdown; in the red run (success path, session_manager_exited) it never reached Dart.
- `test/sec_frontend_events_callback_throw_test.dart` (101) — The committed red test's failing assertion: waited 15 s for the Stopped callback after the throwing Starting callback; Dart received only [manager starting].

## Mechanism

Every Flutter frontend observation (manager states, session statuses, call states, chat messages) is delivered by one FrontendEvents dispatcher task that polls the Dart callback futures directly. The bridge (flutter_rust_bridge 2.13.0) turns an exception thrown by a Dart callback into an error reply, and the generated Rust wrapper converts that reply with expect("Dart throws exception but Rust side assume it is not failable"), i.e. a panic inside the DartFnFuture the dispatcher is polling. dispatch has no catch_unwind, the task's JoinHandle is discarded and start spawns the dispatcher only once, so the panic ends the only dispatcher for the rest of the process lifetime. From then on every later observation is dropped silently: the task's future drops the channel receiver, send fails and discards the error, flush_invocations returns at once, and emit_and_wait waiters resolve with a dropped-sender error that both callers (a dial's Connecting and the manager's Starting) treat as answered, so the core keeps running while the UI learns nothing. Contrary to the hunter's wording, those waiters do not hang; the loss is the silent drop of all later observations. Reproduced end to end: with a real Telepathy over FFI and a managerActive Dart callback that throws on ManagerState.starting, the Rust worker logged the panic, shutdown() completed, and the manager's Stopped state never reached Dart (received: [manager starting]). Incoming chat messages travel only through this dispatcher, so messages arriving after the failure are lost to the user rather than delayed; acceptCall prompts and statistics bypass it and keep working. The current UI callbacks are mostly defensive and no peer-controlled throw was demonstrated: the defect is the missing isolation of the core's only dispatcher from any Dart exception.

## Reproduction (fails on current master)

- Test: `sec_frontend_events_callback_throw: later frontend observations survive a Dart callback exception`
- Files: `test/sec_frontend_events_callback_throw_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_frontend_events_callback_throw_test.dart
```

- Native interface and input: The Dart frontend on the user's device, the principal that implements the FlutterCallbacks handed to the core; a remote peer only through a UI bug that makes a callback throw on peer-driven data. The effect is the permanent silent loss of that device's frontend observations.

- Payload / fixture: `Dart managerActive callback: received.add('manager ${state.name}'); if (state == ManagerState.starting) throw StateError('audit fixture');`; `NetworkConfig(listenPort: 0, bindAddresses: ['127.0.0.1'], relays: ['https://127.0.0.1:1'], pkarrRelay: 'https://127.0.0.1:1') so every network path stays on loopback`; `Identity key of 32 bytes of 0x07 (dummy) and an empty contact list`

Observed result: Fails on master 21d7caa0 (exit 1). The Rust worker logs: thread 'tokio-rt-worker' panicked at telepathy-core/src/frb_generated.rs:6071:23: Dart throws exception but Rust side assume it is not failable: Bad state: audit fixture. shutdown() completes (a diagnostic trace shows session_manager_exited on the success path and shutdown complete) and the assertion fails: after the Dart managerActive callback threw for Starting, no later frontend observation reached Dart (waited 15s); Dart received: [manager starting]. A dispatcher that survives the panic delivers active and then stopped on the same schedule.

## Conditions

- Flutter build (feature flutter) with flutter_rust_bridge 2.13.0, whose generated Rust wrapper turns a Dart callback's exception reply into an expect panic. Native Flutter targets were tested; the wasm build aborts on panic instead of unwinding.
- Any Dart callback handed to FlutterCallbacks throws once; in the reproduction managerActive throws StateError on ManagerState.starting. The current UI callbacks are mostly defensive (saveToDownloads catches everything, playSoundEffect catches only DartError), so no peer-controlled throw was demonstrated.
- No remote authentication is involved: the trigger is a Dart-side exception on the user's own device. A remote peer reaches it only through a UI bug that makes a callback throw on peer-driven data; the effect is confined to that device's frontend.

## Suggested fix

Contain a panicking callback to its own delivery and make the Dart callback contract fallible. Wrap each delivery in an unwind guard inside dispatch so a panic completes only that observation (logged, with its answered sender and ChatCharge released) and the loop keeps running; additionally declare the Dart callbacks as returning a fallible result so the bridge delivers a Dart exception as an Err instead of an expect panic (requires regenerating the bindings). Optionally supervise the dispatcher and respawn it if its task ends while a handle lives, as defense in depth.

Suggested changes:

- `rust/telepathy-core/src/internal/frontend_events.rs`:

```rust
// in dispatch, replace the bare callback future by an unwind-guarded one so only
// the offending observation is lost:
let callback = async move { invoke(&*callbacks, observation).await };
let callback = futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(callback));
let callback = async move {
    if callback.await.is_err() {
        error!(event = "frontend_callback_panicked", "one observation lost to a callback panic; the dispatcher continues");
    }
};
let delivery = deliver(callback, answered, cancellation, charge);
```

- `rust/telepathy-core/src/flutter.rs`:

```rust
// fallible Dart callback contract (regenerate the bindings):
// type DartVoid<A> = Arc<Mutex<dyn Fn(A) -> DartFnFuture<Result<(), DartError>> + Send>>;
async fn notify<A>(void: &DartVoid<A>, args: A) {
    if let Err(error) = (void.lock().await)(args).await {
        error!(event = "dart_callback_failed", %error);
    }
}
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
