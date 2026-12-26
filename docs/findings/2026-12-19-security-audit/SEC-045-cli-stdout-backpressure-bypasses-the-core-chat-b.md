# SEC-045 — CLI stdout backpressure bypasses the core chat backlog bound

**Final status (2026-12-22): fixed.** The CLI counts a chat as delivered once its line is written. Branch: `security-4-admission`. Regression test: `stalled_chat_output_holds_back_chat_and_nothing_else` in `rust/telepathy-cli/src/runner/tests.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood low: The attacker must already be an admitted contact in an active direct call, and memory growth requires stdout backpressure while chat continues. Those preconditions are narrower than ordinary remote chat reachability.; impact medium: The defect permits unbounded peer-paced heap growth in telepathy-cli and can deny service to that process or pressure its shared test worker. The reproduction stopped after crossing the 32-MiB budget and did not demonstrate a crash or impact to unrelated application data.) |
| Confidence | high: Every propagation step is visible in current source, the existing harness supports delayed stdout, and a deterministic production-callback/forwarder test failed with all 33 messages retained beyond the core byte budget. Potential process termination is inferred from unbounded growth rather than directly tested. |
| Fingerprint | `telepathy-cli/src/output.rs:unbounded-event-queue-under-stdout-backpressure` |
| Review chain | found by GLM 5.4 (h49-rust) → also reported by h52-callbacks (kimi-code/k3.1-pro) → reproduced by Kimi k3.1-pro (v74) → final check by Kimi k3.1-pro (f163) |
| Coverage units | `telepathy-cli%20peer-originated%20events%20to%20NDJSON%20stdout :: An%20admitted%20remote%20peer%20produces%20callback%20events%20while%20the%20local%20harness%20delays%20or%20stops%20reading%20stdout` |

## Where the defect is

**Root cause.** Hub::build_callbacks acknowledges message_received after a fire-and-forget send on an UnboundedSender, so FrontendEvents::deliver drops the ChatCharge before the event reaches stdout. run_with_host and spawn_event_forwarder use a second unbounded channel whose sole consumer stops receiving while stdout write_all or flush is pending. Neither stage applies capacity, byte accounting, a drop policy, or backpressure to the core.

**Intended behaviour.** While stdout is backpressured, pending CLI chat output must remain within a finite count and byte budget, and message_received must remain pending when that budget is full so the core ChatCharge is retained and its FrontendUnresponsive protection can end the call.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (393) — A ProtocolMessage::Chat read from the admitted peer is converted to ChatMessage and passed to FrontendEvents::chat. The session frame cap limits each frame to 8 MiB but does not limit the number of frames.
- **propagation** `rust/telepathy-core/src/internal/frontend_events.rs` (153) — The core charges the message against ChatBacklog and dispatches it with the charge. The charge lasts only until the frontend callback completes.
- **propagation** `rust/telepathy-core/src/native.rs` (364) — The native callback surface awaits the closure supplied by telepathy-cli, making that closure the frontend answer that controls charge lifetime.
- **propagation** `rust/telepathy-cli/src/callbacks.rs` (159) — The closure sends Event::from(message) to the unbounded event channel and returns immediately, releasing the core charge while the event still owns its attachments.
- **propagation** `rust/telepathy-cli/src/runner.rs` (203) — The forwarder drains event_rx into the second unbounded channel created by run_with_host, transferring queued peer events toward the stdout writer without applying backpressure.
- **sink** `rust/telepathy-cli/src/output.rs` (32) — The only output consumer serializes one line at a time and awaits stdout write_all and flush. While those awaits are pending it does not poll output_rx, so raw chat events accumulate without a queue bound.

### Evidence
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (329) — The connected controller documents that ChatBacklog is bounded because the remote peer controls arrivals and ends the call on overflow at lines 365-373.
- `rust/telepathy-core/src/internal/frontend_events.rs` (30) — MAX_UNANSWERED_CHAT_MESSAGES is 100; line 33 sets MAX_UNANSWERED_CHAT_BYTES to four 8-MiB frames, or 32 MiB.
- `rust/telepathy-core/src/internal/frontend_events.rs` (367) — deliver drops ChatCharge as soon as the callback future completes, so an immediate queue send removes the message from the core accounting.
- `rust/telepathy-cli/src/callbacks.rs` (15) — Hub.event_tx is a tokio UnboundedSender<Event>.
- `rust/telepathy-cli/src/callbacks.rs` (159) — message_received performs a fire-and-forget send and then returns; no await applies output capacity backpressure.
- `rust/telepathy-cli/src/runner.rs` (64) — run_with_host creates output_tx and output_rx with unbounded_channel after creating the unbounded event channel on line 63.
- `rust/telepathy-cli/src/output.rs` (29) — The writer is the only receiver loop for output_rx and processes one OutputLine at a time.
- `rust/telepathy-cli/src/output.rs` (34) — Each line is written and flushed with awaited stdout operations, so a full pipe stops subsequent receives.
- `rust/telepathy-core/src/internal.rs` (80) — SESSION_MAX_FRAME_LENGTH is 8 MiB, bounding each peer chat frame but not the number accepted over a call.
- `rust/telepathy-core/src/internal/messages.rs` (153) — Attachment contains a name and Vec<u8> data and derives Serialize, so queued chat events retain raw attachment bytes and stdout serialization expands them into JSON.
- `system-tests/tests/test_cli_process.py` (63) — DelayedStdoutCli can hold the real CLI stdout reader behind an asyncio Event, demonstrating that paused stdout is an existing harness state rather than an impossible configuration.
- `rust/telepathy-cli/src/runner/sec_output_backpressure.rs` (80) — The committed fail-first test asserts that a stalled output receiver cannot retain more than the 32-MiB core chat budget.

## Mechanism

An admitted contact in an active direct call can make telepathy-cli retain chat events without an aggregate bound when the stdout reader delays or stops. The core limits unanswered chat deliveries to 100 messages or 32 MiB, but the CLI answers each delivery after an unbounded send and moves the raw message through a second unbounded queue. A stalled stdout writer therefore leaves peer-supplied text and attachment bytes queued in the CLI heap. Continued ordinary chat frames can grow memory until the CLI or its test worker becomes unavailable. The bounded reproduction retained 33 MiB across 33 events, just above the core budget; it did not attempt to exhaust the host.

## Reproduction (fails on current master)

- Test: `runner::sec_output_backpressure::sec_stdout_backpressure_bounds_queued_chat_bytes`
- Files: `rust/telepathy-cli/src/runner.rs`, `rust/telepathy-cli/src/runner/sec_output_backpressure.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy-cli --bin telepathy-cli --retries 0 -E "test(sec_stdout_backpressure_bounds_queued_chat_bytes)" 2>&1 | tee $AUDIT_RUN/agents/v74/scratch/red-run.txt
```

- Native interface and input: A dummy admitted contact in an active direct call sends ordinary chat deliveries to a dummy telepathy-cli frontend whose output consumer has stalled. The local reproduction enters at the production NativeCallbacks boundary after source verification of the peer-to-callback path; it performs no network I/O.

- Payload / fixture: `33 chat messages, each with text "x" and one dummy attachment named "a.bin" containing 1,048,576 zero bytes, for 34,603,008 attachment bytes total.`

Observed result: Nextest failed the security assertion in 0.007 seconds: "stalled stdout retained 34603008 attachment bytes across 33 events; the core's unanswered-chat budget is 33554432 bytes". Summary: 1 test run, 0 passed, 1 failed, 19 skipped. This demonstrates queue growth past the intended bound; no out-of-memory condition was induced.

## Conditions

- The attacker is an admitted remote peer, specifically a saved contact authenticated only by its endpoint id.
- The contact is the peer of an active direct call and is therefore allowed by the protocol to send chat messages with attachments.
- The local user or harness has established or accepted the direct call before chat is accepted.
- telepathy-cli stdout is a pipe or socket whose reader is delayed, paused, or slower than the peer-driven event stream.
- The peer continues sending valid chat frames while the stdout writer is blocked or backpressured.

## Suggested fix

Apply backpressure across both CLI queues. Use bounded event and output channels with capacity one, await sends in the message_received callback and event forwarder, and propagate send errors instead of discarding them. Capacity one in each channel, together with one event in the forwarder and one line being written, retains at most four maximum-size chat frames outside core accounting, equal to the core four-frame byte budget. Further deliveries keep message_received pending so ChatBacklog retains their ChatCharge and can trigger FrontendUnresponsive. Preserve a bounded policy for non-chat command output and add the committed regression test to the normal CLI test suite.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
