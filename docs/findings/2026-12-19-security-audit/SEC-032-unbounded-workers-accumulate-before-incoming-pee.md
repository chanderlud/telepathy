# SEC-032 — Unbounded workers accumulate before incoming peer admission

**Final status (2026-12-22): fixed.** At most 64 connections are in their handshake, for five seconds each, and admission no longer asks the frontend. Branch: `security-4-admission`. Regression test: `a_stalled_frontend_neither_holds_strangers_nor_keeps_contacts_out` in `rust/telepathy-core/tests/core_integration_test/session/admission.rs`, `a_contact_gets_in_while_strangers_stall_their_handshakes` in `rust/telepathy-core/tests/core_integration_test/session/admission.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: The dialer needs only the victim's public endpoint id and network reach, with no interaction or prior relationship, but a lasting backlog requires it to outpace the frontend's serialized contact lookups or a slow or busy frontend; the test parks lookups to control that timing and does not show a production growth rate.; impact low: Each retained unit is a connection worker plus an open QUIC connection, consuming client memory and CPU during a sustained flood on one client. Manager cancellation now releases parked lookups during teardown. No crash, data effect, persistence, or production backlog growth rate was demonstrated.) |
| Confidence | high: The accept loop, unbounded worker collection, admission lookup, and endpoint configuration were re-read at their current lines. The only harness repair was the session/3 ALPN update. The real public manager path then reproduced nine retained workers with nine distinct dummy identities in 2.871 seconds, failing the same bounded-capacity assertion. |
| Fingerprint | `rust-runtime-unbounded-pre-admission-connection-workers` |
| Review chain | reproduced by GLM 5.4 (v32) → final check by GLM 5.4 (f141) |
| Coverage units |  |

## Where the defect is

**Root cause.** Iteration::serve (rust/telepathy-core/src/internal/runtime/manager/iteration.rs:165-179) calls endpoint.accept() and incoming.accept() for every incoming transport connection and pushes a spawned worker into workers: FuturesUnordered<JoinHandle<WorkerExit>> (lines 54 and 172) with no capacity check, per-peer coalescing, or admission deadline. spawn_task is an unbounded spawn (rust/telepathy-core/src/internal/runtime/mod.rs:22-40). Sessions::accept_incoming_session (rust/telepathy-core/src/internal/session/connect.rs:26-96) completes the handshake and then awaits CoreCallbacks::get_contact before the unknown-peer close at lines 64-70. The lookup at lines 49-55 is now raced against manager, iteration, and peer cancellation, but has no admission deadline and retains its connection and worker until an answer or one of those lifecycle cancellations. FlutterCallbacks::get_contact routes through invoke (rust/telepathy-core/src/flutter/callbacks.rs:39-41), whose per-method mutex is held across the Dart future (rust/telepathy-core/src/flutter.rs:367-369). Iteration::drain cancels the iteration scope before joining workers (iteration.rs:320-350), which fixes the former teardown pin but not the live unbounded set. The production endpoint builder (rust/telepathy-core/src/internal/runtime/endpoint.rs:37-41) configures no accepted-connection or admission limit.

**Intended behaviour.** Before admission decides whether a peer is a saved contact or room member, the client keeps at most a bounded number of incoming connections and workers (excess attempts wait at the transport or are refused), coalesces repeated attempts from one peer id, and closes any connection whose admission lookup has not completed within a deadline or whose manager iteration ended, so an unknown endpoint cannot grow the client's retained set; manager drain must not wait on workers that were never admitted.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (165) — The manager accepts incoming transport connections before saved-contact or room admission. Any reachable remote endpoint that completes the iroh handshake reaches this branch.
- **propagation** `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (172) — Every accepted connection gets a spawned worker pushed into the unbounded FuturesUnordered workers collection. The accept loop continues without a semaphore, per-peer coalescing, capacity check, or admission deadline.
- **propagation** `rust/telepathy-core/src/internal/session/connect.rs` (49) — After the handshake, each worker awaits CoreCallbacks::get_contact while holding its connection. Lifecycle cancellation now races this await, but there is no admission deadline and the unknown-peer close runs only after the lookup returns None.
- **propagation** `rust/telepathy-core/src/flutter.rs` (367) — In the Flutter build, invoke holds the per-method mutex across the asynchronous Dart call. Lookups are serialized while other workers and their connections remain retained.
- **sink** `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (334) — Drain joins the retained worker collection after cancelling the iteration scope at line 322. The cancellation releases parked lookups during teardown, but does not limit the set accumulated while the manager is running.

### Evidence
- `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (54) — workers is a plain FuturesUnordered<JoinHandle<WorkerExit>> with no capacity wrapper.
- `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (165) — Some(incoming) = self.endpoint.accept() accepts transport connections in the main select loop without an admission or capacity check.
- `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (172) — self.workers.push(spawn_task(... accept_incoming_session ...)) retains one worker for every accepted connection.
- `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (179) — The accept branch continues directly to the next select iteration, allowing acceptance and spawning to continue as connections arrive.
- `rust/telepathy-core/src/internal/runtime/mod.rs` (22) — spawn_task delegates to flutter_rust_bridge::spawn, spawn_local_task, or tokio::spawn without a pool or concurrency limit.
- `rust/telepathy-core/src/internal/session/connect.rs` (32) — Each worker awaits its transport handshake against manager and iteration cancellation, with no application admission deadline.
- `rust/telepathy-core/src/internal/session/connect.rs` (49) — The get_contact lookup now races manager, iteration, and peer cancellation. While the manager remains active, an unanswered lookup still retains its worker and connection.
- `rust/telepathy-core/src/internal/session/connect.rs` (64) — An unknown peer is closed only after get_contact returns None and rooms.admits returns false.
- `rust/telepathy-core/src/flutter/callbacks.rs` (39) — FlutterCallbacks::get_contact routes every lookup through invoke.
- `rust/telepathy-core/src/flutter.rs` (367) — (method.lock().await)(args).await holds the per-method mutex across the Dart future, serializing lookups without bounding the Rust workers queued behind them.
- `rust/telepathy-core/src/internal/runtime/endpoint.rs` (37) — The production endpoint builder configures identity, crypto provider, ALPN, relay, and discovery without an accepted-connection or admission limit.
- `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (322) — Drain cancels the iteration scope before joining workers, addressing the former stalled-frontend teardown dependency.
- `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (334) — The drain loop still consumes and joins every retained worker before directory close and endpoint close at lines 341 and 350.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_pre_admission_workers.rs` (218) — The repaired regression test uses telepathy/session/3 and asserts retained <= 8. The current run failed with nine unknown-peer connections retained, nine lookups started, zero returned, and zero refused or closed.

## Mechanism

Any remote endpoint that knows the client public iroh endpoint id and can reach it through its relay or directly can complete the transport handshake without being a contact or room member. Iteration::serve accepts every such connection and spawns a worker into an unbounded FuturesUnordered. Each worker holds its QUIC connection while awaiting the frontend get_contact answer, which remains the only admission gate. There is still no capacity bound, per-peer coalescing, or admission deadline. Commit 6f3ff1d925042e5293c90f239fb9252f4fab1a77 added manager, iteration, and peer cancellation around the lookup, so teardown no longer remains pinned by an unanswered frontend, but that change does not bound workers while the manager is running. Flutter still serializes lookups through a per-method mutex. After updating the probe to telepathy/session/3, the fail-first test parked lookups, dialed a contact-less victim from nine fresh identities, and observed all nine connections retained in pre-admission at once.

## Reproduction (fails on current master)

- Test: `sec_pre_admission_workers::sec_pre_admission_workers_are_bounded`
- Files: `rust/telepathy-core/tests/core_integration_test/main.rs`, `rust/telepathy-core/tests/core_integration_test/sec/sec_pre_admission_workers.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_pre_admission_workers_are_bounded)'
```

- Native interface and input: A remote attacker who knows the victim public iroh endpoint id and can reach its endpoint through a relay or directly, with no contact or room relationship, dials repeatedly with fresh identities and holds each connection open without sending application bytes.

- Payload / fixture: `Nine iroh QUIC connections to the victim endpoint with ALPN telepathy/session/3, each from a distinct freshly generated iroh SecretKey through the shared in-process loopback relay, with no stream byte`

Observed result: FAIL in 2.871 seconds at sec/sec_pre_admission_workers.rs:218: nine unknown-peer connections were retained in pre-admission while their contact lookups were pending. Lookups started 9, returned 0, dials refused or closed 0, and the victim acted on every dial. The initial session/2 harness run timed out at 60 seconds before admission and is preserved separately as SEC-032-initial-run.txt.

## Conditions

- No authentication: the dialer needs only a fresh iroh identity and the victim's public endpoint id; it is never a saved contact or room member and needs no user interaction.
- The dialer must reach the victim endpoint through its relay or directly; the test reaches it only through the in-process loopback relay.
- A worker is retained until the frontend answers get_contact; a lasting backlog needs lookups to be slower than the connection arrival rate (a flood, a serialized or busy Flutter frontend). The test parks every lookup to control that timing and does not measure a production backlog growth rate.
- iroh 1.6.0 with noq 1.6.0: max_incoming (65536) bounds only Incoming objects the application has not accepted, and the client accepts immediately, so the transport imposes no bound on retained workers.

## Suggested fix

Bound pre-admission work on the accept path with a semaphore held from accept through the admission decision, refusing or leaving excess attempts at the transport. Coalesce repeated attempts from one peer id while admission is pending, and add an admission deadline so a slow frontend cannot retain workers indefinitely during normal operation. Preserve the manager, iteration, and peer cancellation races added by commit 6f3ff1d925042e5293c90f239fb9252f4fab1a77, and keep the session/3 regression test.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
