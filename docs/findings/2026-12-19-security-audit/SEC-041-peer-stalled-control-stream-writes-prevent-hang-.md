# SEC-041 — Peer-stalled control-stream writes prevent hang-up and call-slot release

**Final status (2026-12-22): fixed.** A writer task owns the control stream. A session that only delivers its last messages takes no new call, and an offer that is never written still expires. Branch: `security-2-writes`. Regression test: `a_hang_up_ends_a_call_whose_peer_stopped_reading` in `rust/telepathy-core/tests/core_integration_test/session/stalled_peer.rs`, `large_attachments_sent_at_the_same_time_both_arrive` in `rust/telepathy-core/tests/core_integration_test/chat.rs`, `a_start_is_refused_while_the_contacts_only_session_finishes` in `rust/telepathy-core/tests/core_integration_test/session/stalled_peer.rs`, `a_redriven_offer_that_is_never_sent_expires_with_the_first_one` in `rust/telepathy-core/tests/core_integration_test/session/stalled_peer.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: Exploitation needs a saved contact, an accepted direct call, and a modified or non-reading peer that sends enough small replies to consume flow-control credit. No video device, media worker, race, or external network position is required.; impact medium: The contact defeats local hang-up for its active call, leaves ActiveDirect blocking later calls, and delays audio teardown until the connection closes. The demonstrated blast radius is the victim's current call and local call availability.) |
| Confidence | high: The complete source path was checked and a committed integration test reproduced the fail-first ActiveDirect result over the real peer transport. Closing only the dummy connection immediately unblocked the controller and audio teardown. |
| Fingerprint | `call-controller.control-stream-write-no-deadline-peer-stops-reading` |
| Review chain | found by GLM 5.4 (h41-bridge) → reproduced by Kimi k3.1-pro (v60) → final check by GLM 5.4 (f149) |
| Coverage units | `rust%2Ftelepathy-core%2Fsrc%2Finternal%2Fvideo%2Fcall%2Fmod.rs%23peer%20Stop%20and%20local%20Stop%20await%20the%20worker%20join%20on%20the%20call%20controller%20task%20%28open%20item%20video_transport-1%29 :: rust%2Ftelepathy-core%2Fsrc%2Finternal%2Fvideo%2Ftransport%2Fmod.rs%23close_sender%20stream.finish%20waits%20on%20a%20peer%20that%20stops%20reading` |

## Where the defect is

**Root cause.** write_message awaits FramedWrite::send without a deadline or cancellation. DirectCalls::call_controller awaits that future inside select! arm bodies, including the video-rejection reply at line 403, so a peer that withholds stream credit prevents every other controller arm from being polled. The end_call fallback only stops waiting for slot release and does not cancel the stuck write or close the connection.

**Intended behaviour.** A peer that stops reading must not be able to hold an active call after local hang-up or session teardown. Control-stream writes need a finite cancellation or deadline path into normal teardown, which stops audio, releases the call slot, emits the terminal state, and permits a later call.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (381) — The active-call read_message arm accepts ProtocolMessage::Video from the admitted remote peer on the session control stream.
- **propagation** `rust/telepathy-core/src/internal/video/call/mod.rs` (375) — An envelope with an unsupported revision and opens_session=true returns an UnsupportedRevision rejection without requiring an existing video session.
- **propagation** `rust/telepathy-core/src/internal/call/controller/mod.rs` (403) — The controller awaits the rejection write inside the read arm body, outside the select! polling of end_call, stop_session, stream errors, and subsequent peer messages.
- **sink** `rust/telepathy-core/src/internal/session/mod.rs` (519) — FramedWrite::send waits for QUIC stream flow-control credit with no timeout or cancellation while the peer refuses to read.

### Evidence
- `rust/telepathy-core/src/internal/session/mod.rs` (513) — write_message serializes the message and awaits transport.send with no deadline or cancellation token.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (332) — The biased select! contains the hang-up and session-stop arms, but their arm bodies and all write_message calls execute inline in the same controller task.
- `rust/telepathy-core/src/internal/video/call/mod.rs` (389) — opens_session=true on an unreadable envelope produces an immediate UnsupportedRevision reply, giving the peer a small state-independent trigger.
- `rust/telepathy-core/src/internal.rs` (368) — When the slot-release wait times out, end_call only records the current state and logs; it does not release the slot or cancel the control write.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (284) — audio.stop runs only after call_controller returns, so the stalled reply also prevents normal audio teardown.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (155) — The call slot is released only after run_direct_call returns, which cannot happen while its controller is parked in write_message.
- `rust/telepathy-core/src/internal/video/transport/mod.rs` (127) — The linked media close_sender boundary uses synchronous finish and reset operations; the reproduced stall is on the session control stream.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_control_stream_write.rs` (149) — The committed real-transport regression asserts that end_call leaves the slot Idle and that a later call is accepted; current code fails with left ActiveDirect and right Idle.

## Mechanism

An admitted contact in an active direct call can send unsupported video offers that each elicit a rejection, then stop reading the session control stream. Once stream flow-control credit is exhausted, the call controller awaits a rejection write inline and cannot poll local hang-up, session teardown, peer Goodbye, or audio stream errors. The public end_call API returns after its five-second fallback without releasing ActiveDirect, so later calls are rejected and audio teardown remains unreachable until the connection closes.

## Reproduction (fails on current master)

- Test: `sec::sec_control_stream_write::sec_control_stream_write_no_deadline`
- Files: `rust/telepathy-core/tests/core_integration_test/main.rs`, `rust/telepathy-core/tests/core_integration_test/sec/mod.rs`, `rust/telepathy-core/tests/core_integration_test/sec/sec_control_stream_write.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_control_stream_write_no_deadline)'
```

- Native interface and input: A dummy saved contact named Mallory calls dummy victim Alice over the in-process relay, accepts Alice's HelloAck, sends unsupported video envelopes, and then keeps the connection open without reading Alice's control stream.

- Payload / fixture: `One valid session/3 Hello with offer_id=1, no ringtone or room hash, and a valid 48 kHz audio header.`; `256 ProtocolMessage::Video frames, each with a distinct 16-byte dummy session id, revision=2, opens_session=true, and an empty body.`

Observed result: The single test failed in 5.305 seconds with `assertion `left == right` failed: sec_control_stream_write_no_deadline: end_call returned without releasing the call slot`, `left: ActiveDirect`, and `right: Idle`. The log also recorded end_call_slot_release_timeout. Closing the dummy peer connection then produced Transport failed on send and audio_input_joined, showing that connection close released the stalled teardown.

## Conditions

- The attacker is an admitted saved contact with a live session, the least-privileged application principal allowed to make a direct call.
- The victim accepts or starts a direct call with the attacker and later requests hang-up.
- The direct call is active. The attacker sends unsupported Video envelopes with opens_session=true and does not read the resulting control-stream replies.
- Enough replies must exhaust the attacker's stream receive window before hang-up. The bounded reproduction sets a 1 KiB window and sends 256 small triggers.

## Suggested fix

At the call-controller write boundary, bound every control-stream send with a finite deadline and make it cancellable by local hang-up and session teardown. Route cancellation or expiry through the existing error/teardown path so audio.stop, call-slot release, and terminal callback delivery still run. Apply the wrapper to video replies, chat, and Goodbye writes rather than adding another timeout only around end_call's slot-release wait.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
