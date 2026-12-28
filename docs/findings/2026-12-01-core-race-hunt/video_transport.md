---
title: Core race hunt — video_transport
date: 2026-12-01
module: telepathy-core
tags: [video-sessions, race-condition, tokio, iroh, quinn, teardown, testing-framework]
problem_type: race-condition
---

# video_transport race hunt (2026-12-01)

Scope: `rust/telepathy-core/src/internal/video.rs` (`VideoSessions`), `internal/video/transport.rs`
(`run_sender`/`run_receiver`, `InboundStreams`), `internal/core/video_call.rs` (`CallVideo`), and
the `request_video_source`/`stop_video_source`/`video_capabilities` handle wrappers.

**Result: no confirmed reproduction.** Four candidates remain *suspected* from reading; the six
starting hypotheses were either refuted by reading or could not be exercised. The reason nothing
could be exercised is a hard harness limit, documented below, not a lack of trying: the
offer → Ready → worker → media-stream path cannot be reached from the integration test crate on
Linux at all.

**Reassessed on 2026-12-28** by the [mutation and stress campaign](../2026-12-27-mutation-stress-campaign/video.md):

- video_transport-1 is fixed as MEDIA-01 of the backend design audit. The controller no longer waits for
  a worker ([write-up](../../solutions/runtime-errors/stopping-a-share-held-up-the-call-2026-12-26.md)).
- video_transport-2 is accepted. The last video events of a call can arrive after its end, and the app
  ignores them (MEDIA-05).
- video_transport-3 is accepted. The slot of a running controller still cannot change. If it did, the call
  would be ending, and the only effect is that the sender's share ends as stopped instead of as torn down.
- video_transport-4 is accepted. `CallVideo::shut_down` now stops the sessions itself, and
  `SessionState::teardown` does the same for a session that ends.

The transport can be tested on Linux now. `internal/video/call/tests/shares.rs` runs whole shares with
scripts in place of FFmpeg and ffplay.

## Summary

| ID | Status | Location | Mechanism | Test | Observed failure |
|---|---|---|---|---|---|
| video_transport-1 | suspected; assessed, left open (real, not a small fix) | `core/video_call.rs:328-342` | `VideoCommand::Stop` awaits the worker join inside the call controller loop; every other control arm (Goodbye, chat, `end_call`, `stop_session`, other video actions) is starved until the worker exits | none (unreachable, see below) | — |
| video_transport-2 | suspected; assessed, left open (benign in Flutter) | `core.rs:2753-2754`, `core/video_call.rs:42-51` | `stop_all(Teardown)` publishes Terminal events to an unbounded channel drained by an independent forwarder task; nothing orders `video_lifecycle(Terminal)` before `call_state(CallEnded)` | none (unreachable) | — |
| video_transport-3 | suspected; assessed, left open (unreachable today) | `core.rs:2880-2882`, `video/transport.rs:29` | Owner-mismatch guard drops `VideoAction::Accepted`/`Identified` streams; dropping a quinn `RecvStream` sends `STOP_SENDING(0)`, and `0 == VIDEO_STREAM_CLOSED`, so the sender reads a dropped stream as a clean receiver close | none (unreachable) | — |
| video_transport-4 | suspected (defensive); assessed, left open (unreachable today) | `video/transport.rs:155-166` | `run_receiver` waits for `cancellation.cancelled()` after the router closes; correct only because `stop_all` always follows `CallVideo`'s drop | none | — |
| H1 stale owner → command lands on a new call | refuted | `state.rs:79-83, 142-153, 1115-1127` | slot `generation` is bumped on every idle→non-idle acquisition and checked by `video_commands(owner)` | — | — |
| H2 two live offers / stale Ready matched | refuted | `video.rs:178-199, 238-252` | `start_local` reserves under the table lock; `ready` requires phase `Offering` and role `Sender`; a late Ready/Stop/Reject for an expired id is a no-op | — | — |
| H5 unreadable envelope ends the call | refuted | `core/video_call.rs:349-366` | scoped to the named session; replies only when `opens_session` | — | — |
| H6 forwarder task outlives the call | refuted (as a leak) | `core/video_call.rs:42-51`, `video.rs:383-388` | forwarder ends when `Arc<VideoSessions>` drops; the only extra `Arc` is the worker supervisor, which exits in `worker_joined` | — | — |

## Why no test could reach the transport

Two independent blockers, both verified on this host (ffmpeg 6.1.1 with `x11grab`/`libx264`/`ffplay`, Xvfb `:93`/`:94` running):

1. **No core can send an offer on Linux.** `ScreenshareConfig::update_recording_config`
   (`src/types.rs:733-765`) only stores a config after `RecordingConfig::test_config()`
   succeeds, and `test_config` → `make_command` → `RecordingConfig::capture_input`
   (`src/internal/video/platform/desktop_ffmpeg.rs:246-278`) only implements
   `Device::DesktopDuplication` and `Device::GdiGrab` — both Windows-only. Every other
   device, including the `Device::X11Grab` that `Device::from_str("X11 Grab")` happily
   parses, returns `ErrorKind::PlatformUnavailable` before ffmpeg is spawned. The real sender
   uses the same `make_command(false)` (`desktop_ffmpeg.rs:439`), so Linux screenshare sending
   is dead end to end, and `request_video_source` on Linux is always
   `VideoStartOutcome::Unavailable(..)`. No offer means no `start_local`, no `admit`, no
   `launch`, no worker, no media stream — every race-prone line in scope is unreachable.
   (Existing `media/video_sessions.rs::idle_session_rejects_video_before_active_call_uses_existing_behavior`
   already tolerates exactly this outcome.)
2. **The harness cannot observe video events.** `construct_mock_callbacks_with_contact_lookup`
   is private to `common.rs` (`common.rs:1549`) and pins `video_lifecycle` to an unbounded
   no-op expectation (`common.rs:1699-1701`); mockall matches it first forever, so a test cannot
   add its own expectation afterwards. The only ways around it are a hand-rolled
   `CoreCallbacks` impl or a change to `common.rs` (out of this hunt's write scope).

Through the handle API alone the only video commands that ever flow on Linux are
`request_video_source` → `Unavailable` (`prepare_video_start` returns before sending) and
`stop_video_source` with an arbitrary id → `NotFound`. Both were traced through
`direct_video_commands` → `video_commands(owner)` → `handle_command(Stop)` for the hang-up,
re-dial, pre-controller and post-controller windows; every window yields `NoSession`/`NotFound`
because the receiver is dropped (`sender.is_closed()`) or the slot generation moved.

### Evidence collected (real nextest output)

Two exploratory tests were built on the recording-callback harness below —
`race_video_transport_peer_hangup_during_active_share_publishes_terminal_before_call_ended` and
`race_video_transport_stop_before_ready_then_new_share_reaches_active_once`. Both are gone from the
tree because they never reached the code under test; they failed deterministically on the
environment precondition, which is the evidence for blocker 1 (run with `DISPLAY=:93`, nextest
default profile plus `--retries 1`, so 2 tries each):

```text
TRY 1 FAIL [   0.021s] telepathy_core::core_integration_test race_video_transport::race_video_transport_peer_hangup_during_active_share_publishes_terminal_before_call_ended
  panicked at telepathy-core/tests/core_integration_test/race_video_transport.rs:292:9:
  ffmpeg x11grab + libx264 test_config failed; DISPLAY=Ok(":93")
TRY 1 FAIL [   0.023s] telepathy_core::core_integration_test race_video_transport::race_video_transport_stop_before_ready_then_new_share_reaches_active_once
  (same panic)
TRY 2 FAIL [   0.019s] (1/2) ...stop_before_ready_then_new_share_reaches_active_once   (same panic)
TRY 2 FAIL [   0.021s] (2/2) ...peer_hangup_during_active_share_publishes_terminal_before_call_ended   (same panic)
Summary [   0.044s] 2 tests run: 0 passed, 2 failed, 138 skipped
```

Command (from `rust/`):
`DISPLAY=:93 cargo nextest run -p telepathy_core --test core_integration_test --features integration-testing -E 'test(race_video_transport)' --no-fail-fast`.
The 20 ms failure time is itself the proof that `capture_input` rejects the device before any ffmpeg
process is spawned. No `TRY 5 FAIL` lines exist for this scope because no finding was reproduced;
every mechanism above is therefore marked *suspected*, none *confirmed*.

### What unlocks the path (for the fix agent)

* Add a Linux arm to `RecordingConfig::capture_input` (`-f x11grab -framerate F -video_size WxH -i $DISPLAY`), or
  make `integration-testing` construct a `ScreenshareConfig` whose recording config bypasses `test_config`.
  With that, the Xvfb + ffmpeg box used here runs the full share (verified manually:
  `ffmpeg -f x11grab -i :93.0 -c:v libx264 -f mpegts -y /dev/null` exits 0).
* Expose a recording callback in `common.rs`, or make `construct_mock_callbacks_with_contact_lookup` `pub(super)`.

The recipe below was built and compiled during this hunt (removed because its tests only failed on the
precondition). It drives two real cores to `VideoPhase::Active` on both sides once a sender exists:

```text
RecordingCallbacks { contacts: Vec<Contact>, transcript: Arc<Transcript> }   // impl CoreCallbacks (RPITIT, plain async fn)
  session_status  → transcript.push(SessionConnected(peer)) on Connected
  call_state      → transcript.push(Call(state))
  video_lifecycle → transcript.push(Video(event))
  get_contact     → contacts.find(|c| c.get_peer_id().as_bytes() == peer_id)
  get_accept_handle → tokio::spawn(async { true });  statistics_callback → no-op impl
Transcript { records: Mutex<Vec<Observed>>, changed: Notify }  // wait_for(): pin + enable() before re-check
build_video_client(): NetworkConfig::mock(0, shared_relay_map(), None, None, None, Some(shared_address_lookup()))
  → TelepathyHandle::new(MockAudioHost::new(..), &net, &screenshare, &Overlay::default(), &codec, RecordingCallbacks)
  → *inner.core_state.identity.write() = Some(key); start_manager(); manager_active.notified()
  // session convergence: poll inner.session_states.read().get(peer).id() until stable (copy of common::wait_for_sessions)
```

Run with `DISPLAY=:93`. Expected first failing candidates to try, in order: finding 1 (park
`message_received` on the sender and race `stop_video_source` against a chat from the peer —
the chat must not be delayed by the worker join), then finding 2 (assert Terminal index < CallEnded
index on both sides across a hang-up during Active).

## video_transport-1: local stop awaits the worker join inside the controller loop (suspected)

`CallVideo::handle_command` (`core/video_call.rs:328-342`):

```rust
VideoCommand::Stop { session_id, result } => {
    let stopped = self.sessions.stop(session_id, VideoTerminalReason::Stopped).await; // joins the worker
    self.offers.remove(&session_id);
    ...
    let sent = write_message(send, &ProtocolMessage::video(control)).await;
```

`VideoSessions::stop` → `claim` moves the session to `Stopping` and then
`joined.cancelled().await` (`video.rs:321-327`) waits for the worker task to exit — FFmpeg
capture/decode shutdown plus the final `stream.finish()`/`stream.stop()`. That await runs on the
call controller's single task. Until it returns, the controller cannot take any other `select!`
arm in `call_controller` (`core.rs:2864-2910`): an incoming `Goodbye` is not read, `end_call`
and `stop_session` are not observed, chat is not delivered, and the peer's video controls
(Stop/Reject for *other* sessions) queue behind it. The design doc says "callers wait for the
join", which is right for the `stop_video_source` caller; it is the controller itself waiting
that is questionable.

Interleaving: sender Active → user presses stop → `stop_video_source` → controller enters
`sessions.stop().await` → (worker slow to join) → peer sends Goodbye → nothing happens on this
side until the worker exits; audio keeps playing. The join is bounded by ffmpeg exit, so the
user-visible effect is a stall of call control proportional to worker shutdown, not a hang.

Fix direction: claim under the lock and send `Stop` to the peer immediately; move the
`joined.cancelled().await` out of the controller (the supervisor already owns the join and
publishes Terminal, so the awaiting caller can be answered from `worker_joined` via a oneshot
in the `Stopping` entry).

**Assessment (fix pass, 2026-12-01): real, left open.** The mechanism holds: `handle_command(Stop)`
awaits `VideoSessions::stop`, which waits for the worker join on the controller task, so every
other `select!` arm in `call_controller` waits for ffmpeg shutdown. The stall is bounded by worker
exit. The skill forbids timeouts inside workers, so that exit is the only bound. The fix moves the join
out of the controller and answers `stop_video_source` from the supervisor. That changes the
joined-teardown protocol (`docs/solutions/architecture-patterns/joined-video-session-teardown.md`)
for both `stop` and `stop_all`, which is not a small, locally verifiable change. It also cannot
be exercised on Linux, where no core can send a share. It needs the Linux capture arm or a Windows
harness first.

## video_transport-2: Terminal video events are not ordered before CallEnded (suspected)

`call` (`core.rs:2741-2754`) awaits `video_state.video.stop_all(Teardown)` after
`call_controller` returns, then `stop_io.cancel()`, joins audio, and only later emits
`CallEnded`. `stop_all` publishes Terminal events with `UnboundedSender::send`
(`video.rs:141-143`); the callback is invoked by the forwarder task spawned per
`VideoSessions` in `session_video` (`core/video_call.rs:42-51`), which is a separate task.
Nothing awaits the forwarder's progress, so `video_lifecycle(Terminal)` can be delivered after
`call_state(CallEnded)` when the forwarder is scheduled late. Flutter applies lifecycle events
keyed to the active direct call; a Terminal after the call was cleared is at best a no-op and
at worst a re-insertion depending on how the key is resolved. On the receiver side the same
window exists through `Goodbye` → `stop_all` → … → `CallEnded(remote)`.

Fix direction: make the forwarder a drain-on-drop or have `stop_all` await the forwarder's
 acknowledgement (e.g. a bounded channel with a sent-count/ack pair) before `call` proceeds
past `stop_all`, or emit CallEnded only after the video table is confirmed drained.

**Assessment (fix pass, 2026-12-01): real ordering gap, benign for the shipped frontend, left
open.** Nothing orders the forwarder against `call_state`. Flutter, however, cannot be hurt by a
late Terminal. `StateController.endOfCall` clears `_videoSessions`. `videoLifecycle` handles a
Terminal by `_videoSessions.remove(key)` and returns early when nothing was removed, so a late
Terminal is a no-op. A non-terminal event needs an active lifecycle on the same direct peer, so
nothing is added back. The "re-insertion" worst case above does not happen. The only visible loss
is a sender failure toast (`rejected`/`failed`/`transportEnded`) whose Terminal is delivered
after `CallEnded`. Teardown Terminals carry `Teardown`, which never toasts. Ordering the
forwarder needs an acknowledgement channel through `VideoSessions`, which is out of proportion
to that effect.

## video_transport-3: dropped Accepted/Identified streams read as a clean receiver close (suspected)

`call_controller` (`core.rs:2879-2883`) applies a `VideoAction` only while
`call_slot.snapshot() == o.owner`; otherwise the action is dropped. For
`VideoAction::Accepted(Ok(stream))`/`Identified(stream)` that drops a `RecvStream`.
quinn 0.11.12 (`quinn/src/recv_stream.rs:523-548`) implements `Drop for RecvStream` as
`stop(0u32.into())`, and `VIDEO_STREAM_CLOSED` is `VarInt::from_u32(0)`
(`video/transport.rs:29`). `close_sender` (`transport.rs:127-145`) treats
`stopped() == Some(Ok(Some(VIDEO_STREAM_CLOSED)))` as a clean receiver close and returns
`Ok(())` → the session ends `Stopped` with no `Stop` sent to the peer, which is the wrong
diagnosis when the stream was actually dropped locally by a stale controller. The window is
narrow (a stale controller that is still in its loop and wins `accept_uni`), and today it is
mostly closed by `biased;` ordering with `end_call`/`stop_session` ahead of `next_action`.
Fix direction: on owner mismatch, `stream.stop(VIDEO_STREAM_REFUSED)` explicitly instead of
dropping, and reserve a non-zero code for "closed" vs. quinn's default.

**Assessment (fix pass, 2026-12-01): mechanism confirmed, unreachable today, left open.** iroh
uses noq 1.5.0, not quinn. Its `Drop for RecvStream` (`noq-1.5.0/src/recv_stream.rs:613-638`)
sends `stop(0)` unless `all_data_read`. An explicit `RecvStream::stop` sets `all_data_read`
(`:288-300`), so an explicit stop does replace the implicit code. The owner-mismatch branch
cannot run while the loop is live, though. `o.owner` is the `ActiveDirect` snapshot from
`activate_direct_call`, and no path changes an `ActiveDirect` slot under a running controller.
`release_if_match` callers use their own snapshot, and the direct-call one runs after `call()`
returns. `release_if_pending_for_peer` and `clear_pending_direct` touch pending states only. The
unconditional `release()` belongs to `audio_test`, which owns an `AudioTest` slot. Revisit if
a parallel fix adds an `ActiveDirect` release (for example on `reset_sessions`). The fix is then
an explicit `stop(VIDEO_STREAM_REFUSED)` in that `call_controller` arm.
**Do not renumber `VIDEO_STREAM_CLOSED`.** Released receivers stop a finished stream with 0. Stream
codes are outside `VIDEO_PROTOCOL_REVISION`, so a new code would make new senders report an old
receiver's normal close as a failure, and old senders would do the reverse.

## video_transport-4: `run_receiver` depends on `stop_all` always following the router (suspected, defensive)

`run_receiver` (`video/transport.rs:155-166`): when the oneshot from `InboundStreams::expect`
closes (router dropped with `CallVideo`), the worker awaits `cancellation.cancelled()` with no
deadline of its own. Today every path that drops `CallVideo` is followed by
`video.stop_all(Teardown)` (`core.rs:2753`, `state.rs:1218`), so the wait is bounded. If
`call` is ever aborted between the controller's return and `stop_all` (task abort at shutdown,
a future refactor that moves the stop), the receiver worker waits forever and the session never
publishes Terminal. The sender's `run_sender` does not have this shape because `open_uni`/`write_preamble`
are wrapped in `cancellable`. Fix direction: bound the wait with the session deadline, or
cancel the session token from `CallVideo::drop`.

**Assessment (fix pass, 2026-12-01): unreachable today, left open.** Between
`controller_future.await` and `stop_all` in `call` there is no `?` or other early return. The
only task abort in core (`helpers.rs` `abort_room_task`, native-only) targets room I/O tasks, not
direct calls. Session teardown runs `SessionState::teardown` → `stop_all(Teardown)` itself. The
skill forbids a worker-side timeout, and cancelling from `CallVideo::drop` would need a synchronous
cancel path on `VideoSessions` that does not exist. Leave it as a review note for any refactor
that moves `stop_all`.

## Refutations (evidence)

* **H1** — `CallSlotSnapshot` carries `generation` (`state.rs:79-83`), bumped in
  `try_acquire` on every idle→non-idle transition (`state.rs:142-153`);
  `SessionState::video_commands` requires `*registered == owner && !sender.is_closed()`
  (`state.rs:1115-1127`). A hang-up + re-dial to the same peer can never match a stale
  snapshot, and between controller exit and slot release the closed receiver yields `NoSession`.
* **H2** — `start_local` checks `occupied(Sender, source)` under `sessions.lock()`
  (`video.rs:185-199`), so two concurrent requests give `Requested` + `AlreadyActive`.
  `ready` filters role `Sender` ∧ phase `Offering` (`video.rs:240-242`); after `expire_offer`
  removed the row, a late `Ready(X)`/`Stop(X)`/`Reject(X)` is a no-op. `offers` and the
  table are mutated together inside the single controller task (`video_call.rs:249-406`).
* **H5** — an unreadable body ends only the named session and replies `Reject(UnsupportedRevision)`
  only if `opens_session` (`video_call.rs:349-366`); the controller's `Video` arm writes
  the reply and continues (`core.rs:2894-2903`). Already covered by
  `newer_video_offer_is_rejected_without_ending_the_call`.
* **H6** — the forwarder exits when `events` closes, i.e. when every `Arc<VideoSessions>`
  drops. Holders are `SessionState.video` and the supervisor spawned in `install`
  (`video.rs:380-388`), which drops its clone in `worker_joined`. No video-specific leak;
  whether `Arc<SessionState>` itself leaks (room predecessor retention) is the
  state_lifecycle scope.

## Observations outside the race brief

* `capture_input` has no Linux device (`desktop_ffmpeg.rs:246-278`), so Linux cannot send a
  screenshare at all even though the capability probe advertises `x11grab`/`libx264`. That is a
  platform bug in its own right and the single biggest blocker to video integration coverage.
* `handle_command(Start)` maps an invalid descriptor to `AlreadyActive` (`video_call.rs:299-302`),
  unreachable today because `prepare_video_start` validates first; noted for the next reader.

