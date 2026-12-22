# SEC-019 — clear_attachments retains peer-sized attachment buffers after the frontend clears them

**Final status (2026-12-22): fixed.** Clearing attachments frees their memory. Branch: `security-3-content`. Regression test: `clearing_attachments_frees_their_memory` in `rust/telepathy-core/src/types.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: Exploitation requires an admitted contact and an active direct call, but then needs only ordinary incoming chat messages with attachments. The retention operation is deterministic and repeats for every message.; impact medium: A peer can cause unbounded cumulative Rust heap retention for the current call in one client process despite the intended cleanup. The demonstrated effect is retention of a full 1 MiB allocation after clear; process termination or device-wide exhaustion was not demonstrated.) |
| Confidence | high: Current source preserves the direct truncate operation and frontend retention behavior. The new FrontendEvents backlog applies only before delivery. The real public Rust method reproducibly fails the direct capacity assertion with the expected retained size at the current revision. |
| Fingerprint | `telepathy-core/src/types.rs:ChatMessage.clear_attachments:truncate-retains-attachment-capacity` |
| Review chain | found by GLM 5.4 (h44-flutter-utils) → also reported by wave 10 hunters → reproduced by Kimi k3.1-pro (v03) → final check by GLM 5.4 (f145) |
| Coverage units | `lib%2Fwidgets%2Fchat%2Fmessage_item.dart%23peer%20chat%20text%20retained%20and%20laid%20out%20without%20a%20size%20bound :: lib%2Fcontrollers%2Fchat_controller.dart%23messages%20list` |

## Where the defect is

**Root cause.** rust/telepathy-core/src/types.rs:196 calls attachment.data.truncate(0) in ChatMessage::clear_attachments. Truncation changes the vector length but preserves its capacity and heap allocation, contrary to the frontend's memory-release intent.

**Intended behaviour.** After the frontend has saved an attachment and called clear_attachments, the ChatMessage should release each attachment data allocation while retaining message metadata, so a retained chat list does not retain peer-sized buffers.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (381) — A ProtocolMessage::Chat frame from the admitted call peer is decoded with its text and attachments. SESSION_MAX_FRAME_LENGTH bounds each frame to 8 MiB, not aggregate bytes across messages.
- **propagation** `rust/telepathy-core/src/internal/call/controller/mod.rs` (394) — The decoded attachment vectors are moved into ChatMessage and queued through FrontendEvents without awaiting the frontend.
- **propagation** `rust/telepathy-core/src/internal/frontend_events.rs` (153) — The dispatcher sends the Chat observation. ChatBacklog bounds only deliveries the frontend has not answered, not ChatMessage objects already delivered and retained by Dart.
- **propagation** `rust/telepathy-core/src/flutter/callbacks.rs` (55) — The Rust-owned ChatMessage crosses the Flutter bridge as an opaque object whose Rust allocation remains live while Dart retains it.
- **propagation** `lib/controllers/chat_controller.dart` (136) — After adding the message to messages at line 117 and saving every cloned attachment, Dart calls message.clearAttachments with the stated intent to remove attachment data from memory.
- **sink** `rust/telepathy-core/src/types.rs` (196) — Vec::truncate(0) empties each attachment logically but retains its peer-sized heap allocation until the ChatMessage is dropped.

### Evidence
- `rust/telepathy-core/src/types.rs` (196) — The implementation calls attachment.data.truncate(0), which preserves Vec capacity.
- `rust/telepathy-core/src/types.rs` (186) — The attachments getter clones every attachment's bytes before the frontend saves them.
- `rust/telepathy-core/src/internal/messages.rs` (155) — Attachment owns its data as Vec<u8>, so truncate operates directly on the decoded peer-sized buffer.
- `lib/controllers/chat_controller.dart` (117) — messageReceived adds the opaque message to the retained messages list before processing attachments.
- `lib/controllers/chat_controller.dart` (135) — The comment explicitly states that clearAttachments is intended to remove attachment data from memory.
- `lib/controllers/chat_controller.dart` (263) — The current chat cleanup clears messages, bounding retention to the chat lifetime rather than releasing each buffer when clearAttachments is called.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (394) — The controller emits the ChatMessage through FrontendEvents and immediately continues its loop. Delivery is asynchronous, but each delivered object remains retained by the Dart message list.
- `rust/telepathy-core/src/internal/frontend_events.rs` (218) — ChatBacklog charges message and byte counts only until the frontend answers. It does not limit the cumulative attachments retained after messageReceived returns.
- `rust/telepathy-core/src/internal.rs` (80) — SESSION_MAX_FRAME_LENGTH is 8 MiB per control frame and does not impose an aggregate chat-memory limit.
- `rust/telepathy-core/src/types.rs` (1103) — The committed regression test constructs a real ChatMessage with a 1 MiB dummy attachment, calls the public clear_attachments method, and requires zero retained capacity at line 1118.

## Mechanism

An admitted contact in an active direct call can send repeated chat attachments bounded only by the 8 MiB per-frame limit. The controller now queues each ChatMessage through FrontendEvents. After delivery, Flutter adds the opaque message to its current-call message list, saves cloned attachment bytes, and calls clearAttachments to remove the data from memory. Rust implements that operation with Vec::truncate(0), so every allocation remains owned by the retained message. The unit test demonstrates that a 1 MiB attachment still has 1 MiB of capacity after the public clear_attachments method returns. Repeated delivered messages therefore grow Rust-side memory for the life of the current chat despite the cleanup step. The list is cleared when the call ends or clearState is called. No crash or out-of-memory termination was tested.

## Reproduction (fails on current master)

- Test: `types::tests::sec_clear_attachments_releases_peer_buffer_capacity`
- Files: `rust/telepathy-core/src/types.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --lib --features native --retries 0 -E 'test(sec_clear_attachments_releases_peer_buffer_capacity)'
```

- Native interface and input: A dummy admitted contact in an active direct call supplies Chat attachments. The bounded unit reproduction models the decoded result with one locally constructed ChatMessage and invokes the same public cleanup method used by Flutter.

- Payload / fixture: `ChatMessage { text: Partitur, receiver: freshly generated dummy public key, timestamp: local now, attachments: [Attachment { name: clip.bin, data: 1,048,576 bytes of 0xA5 }] }`

Observed result: The test remains red at rust/telepathy-core/src/types.rs:1118. Clearing attachments must release their heap allocations, but the actual retained capacity is 1,048,576 bytes instead of zero. Nextest ran one test and reported 0 passed, 1 failed, 231 skipped.

## Conditions

- The remote peer is an admitted contact authenticated by endpoint id; no unauthenticated access is claimed.
- A direct call with that contact is active, normally because the local user placed or accepted the call.
- The Flutter frontend processes the callback through ChatStateController.messageReceived, which saves attachments and then calls clearAttachments.
- The current-call messages list retains the ChatMessage objects; repeated Chat frames with nonempty attachments create the cumulative retention.

## Suggested fix

In ChatMessage::clear_attachments, replace every attachment data Vec with a new empty Vec (or use std::mem::take) so the old allocation is dropped immediately. Keep the committed capacity regression test; do not rely only on truncate or on observing a clone returned by attachments().

Suggested change:

- `rust/telepathy-core/src/types.rs`:

```rust
pub fn clear_attachments(&mut self) {
    for attachment in self.attachments.iter_mut() {
        attachment.data = Vec::new();
    }
}
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
