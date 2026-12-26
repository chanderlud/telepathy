# SEC-049 — Unanswered chat deliveries survive call teardown and accumulate across calls

**Final status (2026-12-22): fixed.** Unanswered chat is dropped when its call ends because the frontend stopped answering. Branch: `security-4-admission`. Regression test: `frontend_events_chat_flood_ends_call_as_frontend_unresponsive` in `rust/telepathy-core/tests/core_integration_test/frontend/stalled_frontend.rs`, `a_chat_followed_at_once_by_a_goodbye_is_delivered` in `rust/telepathy-core/src/internal/call/controller/tests.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: Needs a saved contact in an active call and a victim frontend that leaves chat deliveries unanswered; the production Dart handler returns at its first await, so an unblocked frontend answers each delivery at once. Growth across calls further needs the stalled frontend to keep accepting calls over repeated cycles.; impact low: Process memory on the victim's device: per ended call up to the backlog bound (100 messages or 32 MiB) plus what arrives before the goodbye, growing per cycle only while the frontend stays unanswered. No data exposure or code execution, and the memory is returned when the frontend resumes: sustained effort for minimal gain.) |
| Confidence | high: The source is unambiguous (chat passes no cancellation, deliver can only complete through its callback, and no call-end path touches in_flight) and two integration tests reproduce the retention through the real call controller and dispatcher over the in-process relay with deterministic counts (101 and 202 deliveries on repeated runs). |
| Fingerprint | `frontend-events/chat:unanswered-deliveries-survive-call-teardown` |
| Review chain | found by Kimi k3.1-pro (h39-call), Kimi k3.1-pro (c13-critic) → reproduced by GLM 5.4 (v65) → final check by Kimi k3.1-pro (f156) |
| Coverage units | `rust%2Ftelepathy-core%2Fsrc%2Finternal%2Fcall%2Fcontroller%2Fmod.rs%23Chat%7Btext%2Cattachments%7D :: rust%2Ftelepathy-core%2Fsrc%2Finternal.rs%23SESSION_MAX_FRAME_LENGTH`, `rust%2Ftelepathy-core%2Fsrc%2Finternal%2Ffrontend_events.rs%23FrontendEvents :: frontend%20observation%20dispatch%3A%20queue%20bounds%2C%20ordering%2C%20dropped%20events%20and%20resource%20ownership%20when%20a%20frontend%20stalls` |

## Where the defect is

**Root cause.** FrontendEvents::chat (frontend_events.rs:155) dispatches Chat with cancellation None, so deliver (frontend_events.rs:341-371) can only leave its select through the callback completing; until then the charge and the callback future stay in the dispatcher's in_flight set. ChatBacklog is a per-call counter with no lifetime link to those deliveries: call_controller (controller/mod.rs:330-374) drops the backlog on every exit path, including the overflow that is meant to release the call's resources, but dropping it cancels nothing. Each new call builds a new ChatBacklog, so the earlier call's deliveries are never reclaimed.

**Intended behaviour.** When a direct call ends for any reason, the chat deliveries charged to that call that the frontend has not answered are abandoned without waiting for the frontend: their callback futures are dropped and their backlog charge returned. The frontend has already been invoked for each message, so it still receives them; only the Rust-side retention ends with the call, and a peer's chat never outlives the call it was sent in.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (393) — A saved contact's Chat frame is decoded from the session stream and becomes a ChatMessage handed to FrontendEvents::chat with this call's ChatBacklog.
- **propagation** `rust/telepathy-core/src/internal/frontend_events.rs` (155) — The message is charged to the per-call backlog and sent with answered None and cancellation None, so nothing but the frontend answering can end the delivery.
- **propagation** `rust/telepathy-core/src/internal/frontend_events.rs` (324) — The callback is invoked and, still pending, pushed into the dispatcher's global in_flight set, which has no association with the call that owns the charge.
- **sink** `rust/telepathy-core/src/internal/frontend_events.rs` (367) — drop(charge) and the release of the callback future run only after the select at lines 360-365 completes; with cancellation None the cancelled branch is pending forever (line 351), and no call-end path reaches this delivery, so it stays retained until the frontend answers.

### Evidence
- `rust/telepathy-core/src/internal/frontend_events.rs` (30) — MAX_UNANSWERED_CHAT_MESSAGES (100) and MAX_UNANSWERED_CHAT_BYTES (line 33, four maximum frames) bound one call's unanswered chat; nothing bounds the calls.
- `rust/telepathy-core/src/internal/frontend_events.rs` (155) — chat() passes None for answered and cancellation; only emit_until (line 134) supplies a CancellationToken.
- `rust/telepathy-core/src/internal/frontend_events.rs` (324) — An unanswered delivery is pushed into in_flight; only its own completion (line 332) removes it.
- `rust/telepathy-core/src/internal/frontend_events.rs` (338) — After the channel closes the dispatcher still awaits every in_flight delivery, so even shutdown never drops an unanswered chat delivery.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (330) — Each call_controller run creates a fresh ChatBacklog.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (367) — The overflow branch ends the call 'so its resources are released' (comment at lines 365-366) but abandons no delivery: the ChatBacklog is merely dropped when the loop breaks.
- `rust/telepathy-core/src/flutter/callbacks.rs` (55) — The production callback moves the ChatMessage into the Dart invocation and awaits it, so an unanswered delivery owns the message until Dart answers.
- `rust/telepathy-core/tests/core_integration_test/frontend/stalled_frontend.rs` (570) — The existing C5 test's own comment: 'The earlier deliveries are still unanswered; a new call has its own backlog.'
- `rust/telepathy-core/tests/core_integration_test/sec/sec_chat_backlog_retention.rs` (312) — The red tests' assertion: after the call ended as FrontendUnresponsive and the slot is idle, 101 deliveries (1,659,517 bytes) are still held; after a second call, 202 (3,319,034 bytes).

## Mechanism

A saved contact in an active direct call can send chat faster than the victim's frontend answers it. The call's ChatBacklog bounds the unanswered deliveries per call (100 messages or 32 MiB) and, on overflow, ends the call with FrontendUnresponsive so that, in the controller's own words, its resources are released. But FrontendEvents::chat gives each delivery no cancellation and no call-end path abandons them: the dispatcher keeps every invoked chat delivery, its callback future and its ChatCharge, in its global in_flight set until the frontend answers. Each new call starts with a fresh backlog while the earlier call's deliveries remain, so call cycles against a frontend that stays unanswered retain peer-controlled text and attachments beyond the lifetime of the calls that sent them. The red test shows 101 deliveries (1,659,517 bytes) still held after the first ended call and 202 (3,319,034 bytes) after a second.

## Reproduction (fails on current master)

- Tests: `sec_chat_backlog_unanswered_deliveries_released_when_call_ends`, `sec_chat_backlog_unanswered_deliveries_accumulate_across_calls`
- Files: `rust/telepathy-core/tests/core_integration_test/main.rs`, `rust/telepathy-core/tests/core_integration_test/sec/mod.rs`, `rust/telepathy-core/tests/core_integration_test/sec/sec_chat_backlog_retention.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_chat_backlog_unanswered_deliveries_released_when_call_ends) | test(sec_chat_backlog_unanswered_deliveries_accumulate_across_calls)'
```

- Native interface and input: A saved contact (Bob) on the other end of a direct call with the victim (Alice), whose frontend is not answering chat deliveries.

- Payload / fixture: `Up to 150 Chat frames, each 'Lieferstatus Nr. <n>: unterwegs 🚚' with one 16 KiB attachment 'beleg-<n>.bin' (bytes 0..250 repeating), built with TelepathyHandle::build_chat and sent with send_chat unt`; `A second identical call cycle after the first ended as FrontendUnresponsive.`

Observed result: Both tests fail on the assertion at sec_chat_backlog_retention.rs:312 (nextest exit 100): 'after the call ended as FrontendUnresponsive: 101 chat deliveries (1659517 bytes of peer-controlled text and attachments) are still held by the frontend dispatcher after their call ended and the call slot went idle; an ended call must release its unanswered chat deliveries without the frontend answering' and 'after two calls ended as FrontendUnresponsive (the first left 101 deliveries / 1659517 bytes retained, the second raised the total to 202 / 3319034 bytes): 202 chat deliveries (3319034 bytes of peer-controlled text and attachments) are still held by the frontend dispatcher after their call ended and the call slot went idle'. Reproduced twice with identical counts.

## Conditions

- The sender is a saved contact in an active direct call with the victim. Chat inside a call is the authority the design gives a contact; the gain is retention beyond the call's lifetime.
- The victim's frontend must leave chat deliveries unanswered (a stalled or busy Dart isolate). The production Dart handler is void async and returns at its first await, so an unblocked frontend answers each delivery at once and releases its charge.
- Each call cycle after the first needs the victim to accept the contact's incoming call or to place one; a fully blocked frontend answers no accept prompt, which caps the cycle count.
- Growth across calls needs the frontend to stay unanswered over repeated call cycles; the retained deliveries are released as soon as it answers, so the retention lasts only while it is stalled.

## Suggested fix

Tie each call's chat deliveries to the call's lifetime. Give BacklogState an `ended` CancellationToken that FrontendEvents::chat passes as the delivery's cancellation, and cancel it when the call's ChatBacklog is dropped (call_controller creates it at line 330 and leaves it on every exit path, so a Drop impl covers overflow, hang-up, goodbye and session stop alike; remove the unused Clone from ChatBacklog so a stray clone cannot end the claim early). The invocation already happened, so the frontend still sees every message; only the Rust-side wait and charge are dropped. Keep the existing per-call overflow bounds and update the comment at controller/mod.rs:365-366 to say the deliveries are released too. The two sec_chat_backlog tests then pass.

Suggested changes:

- `rust/telepathy-core/src/internal/frontend_events.rs`:

```rust
/// The chat deliveries of one direct call that the frontend has not answered.
/// Dropping the backlog ends the call's claim on them: deliveries the frontend
/// has not answered are abandoned.
#[derive(Default)]
pub(crate) struct ChatBacklog {
    inner: Arc<BacklogState>,
}

#[derive(Default)]
struct BacklogState {
    messages: AtomicUsize,
    bytes: AtomicUsize,
    overflowed: CancellationToken,
    /// Cancelled when the call that owns this backlog ends.
    ended: CancellationToken,
}

impl Drop for ChatBacklog {
    fn drop(&mut self) {
        self.inner.ended.cancel();
    }
}

pub(crate) fn chat(&self, backlog: &ChatBacklog, message: ChatMessage) {
    let charge = backlog.charge(&message);
    let cancellation = backlog.inner.ended.clone();
    self.send(Observation::Chat(message), None, Some(cancellation), Some(charge));
}
```

- `rust/telepathy-core/src/internal/call/controller/mod.rs`:

```rust
        self.events.call_state(CallState::Connected);
        // Chat the frontend has not answered yet, bounded because a remote peer
        // controls how much arrives. Dropping the backlog when this loop leaves
        // abandons the deliveries the frontend has not answered.
        let chat_backlog = ChatBacklog::default();
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
