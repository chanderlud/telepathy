---
title: Core race hunt — protocol & chat transport findings
date: 2026-12-01
module: telepathy-core
tags: [race-hunt, chat, protocol, session, deterministic-tests]
problem_type: race-condition
scope: protocol_transport
status: complete
---

# Protocol & chat transport findings (orchestrator scope)

Scope: the wire protocol and per-session message routing that is not owned by the
five function-oriented hunts — `internal/messages.rs`, the length-delimited framing
(`SessionTransport`, `read_message`/`write_message`), the session chat channel
(`send_chat` → `message_channel` → `call_controller`), and the room audio
transport registry in `internal/connections.rs`.

Reproducing tests: `rust/telepathy-core/tests/core_integration_test/race_protocol_transport.rs`

Run:

```sh
cd rust
cargo nextest run -p telepathy_core --test core_integration_test --features integration-testing \
  -E 'test(race_protocol_transport)'
```

The repo nextest profile (`rust/.config/nextest.toml`) has `retries = 4`, so a test
must fail on all five attempts to be reported FAILED. Every confirmed finding below
failed 5/5.

## Summary

| ID | Status | Location | Mechanism | Test | Observed failure |
|---|---|---|---|---|---|
| protocol_transport-1 | fixed | `internal.rs` `send_chat` (channel created in `core.rs` `initialize_session`, `channel::<ProtocolMessage>(8)`) | `send_chat` awaits a bounded per-session channel that only `call_controller` drains; with a connected session and no call it fills after 8 messages and the 9th blocks forever | `race_protocol_transport_send_chat_blocks_forever_without_active_call` | 5/5 FAIL — `send_chat #9` still pending after 5 s; passes after the fix |
| protocol_transport-2 | fixed | same | Chat accepted outside a call is parked in the session channel and flushed to the peer by the next call's controller | `race_protocol_transport_stale_chat_is_flushed_on_the_next_call`, `race_protocol_transport_chat_queued_at_hang_up_is_not_flushed_into_the_next_call` | 5/5 FAIL — B receives `"typed-before-any-call"` during the next call; passes after the fix |
| protocol_transport-3 | **Fixed** (suspected; mechanism verified in noq 1.5.0) — tombstones hold the removed `Connection` and are consumed by the uplink on its next frame | `connections.rs` `RoomConnectionRegistry` (`removed: HashSet<usize>`) | `Connection::stable_id()` is the heap address of the connection state; removed ids are never pruned, so a reconnect allocated at a recycled address is treated as removed and never receives room audio | none (not forceable through the API) | — |

## protocol_transport-1: `send_chat` blocks forever once the session chat channel is full

**Status: Fixed.** `send_chat` now requires an `ActiveDirect` slot for the receiver and the
running call controller's per-call registration (`SessionState::video_commands(owner)`),
returns `ErrorKind::NoActiveCall` ("No active call with this contact") otherwise, and races the
channel send against that registration closing. Write-up:
[chat-outside-active-call-parked-2026-12-01.md](../../solutions/runtime-errors/chat-outside-active-call-parked-2026-12-01.md).

The original test asserted that the first eight sends with no call return `Ok`, which encoded
the defect as the contract; it now asserts that all nine return `NoActiveCall` promptly. The
no-session path, which used to return `Ok(())` and drop the message, returns the same error.

**Location.** `TelepathyHandle::send_chat` (`rust/telepathy-core/src/internal.rs`) looks the
peer's `SessionState` up in `session_states` and does
`state.message_sender.send(message).await`. `message_sender` is the sending half of the
bounded `tokio::sync::mpsc` channel (`channel::<ProtocolMessage>(8)`) created once per
session in `TelepathyCore::initialize_session` (`core.rs`). The only consumer of the
receiving half is `call_controller` (`core.rs`, `o.message_receiver.recv()`), which runs
only while a direct call is active.

**Interleaving.**

1. A establishes a session to B (`start_session`). No call is placed. `session_states[B]`
   exists and the session status is `Connected`.
2. A calls `send_chat` eight times. Each returns `Ok(())` immediately; the messages sit in
   the channel. Nothing on A or B ever reads them.
3. A calls `send_chat` a ninth time. `Sender::send` waits for capacity that will only appear
   when a call controller next runs. The caller (in the app, the chat widget's
   `await telepathy.sendChat(...)`, which then clears the input and appends the message to the
   list) never completes.

There is no active-call check anywhere on this path. The no-session path deliberately drops
the message and returns `Ok(())` (`send_chat_without_session`), so the two "no call" situations
have opposite behaviour: dropped vs. parked-forever.

**Evidence.**

```
thread 'race_protocol_transport::race_protocol_transport_send_chat_blocks_forever_without_active_call' panicked at
telepathy-core/tests/core_integration_test/race_protocol_transport.rs:113:5:
BUG protocol_transport-1: send_chat blocked forever with a connected session and no active call;
the bounded session chat channel (capacity 8) is full and only call_controller drains it
TRY 5 FAIL [   5.787s] (5/5 attempts)
```

**Why it is a bug.** The Rust future never resolves, so the UI's send action hangs with no error
dialog, and the eight parked messages are delivered later (finding 2). The same applies to a
room peer: `room_controller` never reads `message_channel`, so chat to a room member parks
and then blocks.

**Fix direction.** Gate `send_chat` on the call slot / call controller for that peer (e.g.
return `ErrorKind::NoActiveCall`) instead of awaiting a channel nobody drains. If "queue until
the next call" is ever intended, it must be bounded and documented; today it is neither.

## protocol_transport-2: chat queued outside a call is flushed into the next call

**Status: Fixed.** Same gate as protocol_transport-1, plus `call_controller` drains the session
channel with `try_recv` before `CallVideo::new` opens the call's registration, so chat accepted
for an earlier call that ended before writing it is discarded instead of delivered into the
next call. The original test expected the pre-call send to return `Ok`; it now expects
`NoActiveCall` and also checks that a message sent inside the call is delivered (and is the
only one). The new `race_protocol_transport_chat_queued_at_hang_up_is_not_flushed_into_the_next_call`
covers the variant the gate alone cannot: eight messages accepted while A's controller is held
in a parked `message_received` callback, a ninth waiting for capacity, then a hang-up and a
second call on the same session. It fails without the drain (B receives the eight stale
messages) and without the `closed()` race (the ninth send stays blocked and lands in the
second call).

**Location.** Same channel; `call_controller` starts its loop with
`select! { ... o.message_receiver.recv() => write_message(...) }` and nothing drains stale
messages when the controller starts or when it exits.

**Interleaving.**

1. Session A↔B established, no call. A `send_chat("typed-before-any-call")` → `Ok(())`.
2. A calls B. Both controllers start and emit `Connected`.
3. A's controller immediately pops the parked message and writes it to B. B's
   `call_controller` receives `ProtocolMessage::Chat` and fires `message_received`.

**Evidence.**

```
thread 'race_protocol_transport::race_protocol_transport_stale_chat_is_flushed_on_the_next_call' panicked at
telepathy-core/tests/core_integration_test/race_protocol_transport.rs:330:5:
BUG protocol_transport-2: B received ["typed-before-any-call"] during a call that started after
the message was sent; chat queued outside a call must not be flushed into a later call
TRY 5 FAIL [   0.872s] (5/5 attempts)
```

**Why it is a bug.** The receiver stamps `Local::now()` on receipt, so a message typed hours
earlier appears inside an unrelated later call with the new call's timestamp. Together with
finding 1 this means chat outside a call is neither rejected nor delivered — it is queued for an
unbounded time.

**Fix direction.** Same gate as finding 1; additionally drain `message_channel` in
`call_controller` on entry (or when `call_handshake` returns) so a parked message can never
outlive the call it was typed in.

## protocol_transport-3 (suspected): room audio registry keyed by a recyclable connection identity

**Location.** `rust/telepathy-core/src/internal/connections.rs`

```rust
pub(crate) struct RoomConnectionRegistry {
    pending: Mutex<Vec<Connection>>,
    removed: Mutex<HashSet<usize>>,   // never pruned
}
```

`remove(&connection)` inserts `connection.stable_id()` into `removed`;
`DynamicConnection::send` drops every pending or active connection whose id is in `removed`.

`stable_id()` is not a unique token over time — in noq 1.5.0 (`src/connection.rs:1405`):

```rust
pub(crate) fn stable_id(&self) -> usize {
    &*self.0 as *const _ as usize
}
```

it is the heap address of the connection state.

**Interleaving.**

1. Peer P leaves the room: `connection_sender.remove(&c1)` → `removed.insert(addr(c1))`; the
   last `Connection` clone is dropped and the state allocation is freed.
2. P rejoins: the new connection `c2` is created; the allocator hands back the same chunk
   (common for a just-freed, same-size allocation), so `c2.stable_id() == addr(c1)`.
3. `connection_sender.push(c2)`; the next `DynamicConnection::send` sees
   `is_removed(c2) == true` and never adds `c2` to the room uplink. P is in the room
   (`CallState::Join` delivered) but receives no audio until it reconnects again.

**Not reproduced deterministically.** The collision depends on allocator address reuse, which
cannot be forced through the public API. The mechanism is verified from source.

**Fix direction.** Stop keying tombstones by `stable_id()`: either assign the registry's own
monotonic id when a connection is pushed (return a removal token to the caller), or only keep a
tombstone while a matching connection is still in `pending` (clear it once the pending list no
longer contains the id). Add a unit test in `connections.rs` that pushes two live connections,
removes one, and asserts the other still receives on `send` — the current test module already
constructs `RoomConnectionRegistry` directly.

**Resolution (2026-12-01, branch `codex/race-fix-room-join`): fixed.** A tombstone now holds a
clone of the removed `Connection`, so its address cannot be reused while the tombstone exists,
and `DynamicConnection::send` takes and drops all tombstones after applying them (it drains
`pending` first, so a removal that lands between the two steps is applied on the next frame).
A tombstone therefore lives for at most one uplink frame instead of the whole room. No unit test
was added. The suggested test (remove one of two live connections) passes on the old code too,
because the bug needs allocator address reuse, which a test cannot force. Also,
`connections.rs` has no existing harness that builds a `Connection` (its test module only
covers the jitter buffer). The room controller's own `stable_id` maps (room_controller-5) were
re-checked and are sound: every id they compare belongs to a connection kept alive by the map
entry or by the handshake that sends `Leave`. Write-up:
[room-connection-tombstone-address-reuse-2026-12-01.md](../../solutions/runtime-errors/room-connection-tombstone-address-reuse-2026-12-01.md).

## Checked and found sound

- speedy decoding of hostile frames: `read_vec` validates `can_read_at_least(required)`
  before `Vec::with_capacity(length)`, so length prefixes cannot force large allocations
  (speedy 0.8.7 `reader.rs:514-522`). Frame size is bounded by `SESSION_MAX_FRAME_LENGTH`
  (8 MiB) on both directions; `Hello.ringtone` is re-checked against `MAX_RINGTONE_LENGTH`
  before prompting.
- `AudioHeader::is_valid` rejects `NaN`/`inf` `residual_bits` (comparison with NaN is false).
- Stray `KeepAlive` frames are tolerated by every read loop (`session_inner`,
  `handle_outgoing_hello_response`, `initialize_session`).
- `audio_output` treats any `try_send` error as "channel closed"; the output channel is an
  unbounded kanal channel (`setup_output`), so only a real close can produce that error.
- `AudioJitterBuffer`: idle/talkspurt re-anchoring, keep-alive floor handling and the
  `MAX_BUFFERED_FRAMES` restart path are consistent; `min_seq` cannot drop legitimate audio
  because the sender's sequence space is monotonic per session.
