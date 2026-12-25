# Prototype: prompts with ids, one CoreEvent handler, no NativeTelepathy

Worktree: `/home/coder/workspaces/telepathy-worktrees/backend-audit-proto-events`, detached at
`614213e1`, four local commits, nothing pushed. Patches in `phase3/proto-events/patches/`
(`0001` to `0004`), logs in `phase3/proto-events/logs/`, line counter in
`phase3/proto-events/count-lines.sh`.

Read first: BRIEF.md, phase2/verify-api.md (section 3), phase1/frontend-api.md,
phase2/verify-tests.md, phase3/repro-api/README.md, AGENTS.md, the frb-bindings and
rust-testing skills.

## Steps and measurements

Lines are added and removed in each commit, counted with `git diff -U0` per file class.
Generated means `lib/core/rust/**` and `rust/telepathy-core/src/frb_generated.rs`.
In-file unit tests (`#[cfg(test)]` modules under `src/`) are counted apart from
production Rust. "Tests" under Rust means `tests/**`.

| Step | Commit | Rust | Rust unit tests | Rust tests | Dart | Dart tests | Generated | Docs |
|---|---|---|---|---|---|---|---|---|
| 1 Order + contact names | `47bea39f` | +72 −1 | 0 | 0 | +10 −2 | +39 −7 | 0 | 0 |
| 2 Prompts with ids, `answer_call` | `c5c7cb73` | +640 −386 | +143 −94 | +285 −214 | +55 −37 | +8 −1 | +555 −884 | +14 −4 |
| 3 One `CoreEvent`, one handler | `54cb4290` | +486 −732 | +57 −83 | +126 −135 | +72 −40 | +83 −85 | +1961 −1503 | +23 −20 |
| 4 Drop `NativeTelepathy`, `start_manager(&self)` | `3e3d1bac` | +69 −279 | +6 −6 | +16 −16 | 0 | 0 | +5 −61 | 0 |
| **Total** | | **+1046 −1181** | +184 −157 | +399 −337 | +135 −77 | +128 −91 | +2222 −2149 | +37 −24 |

Hand-written production Rust net: **−135**. Dart production net: **+58**. The
generated code is net +73: `types.freezed.dart` gains 851 lines for the `CoreEvent`
sealed class, while the codec files lose about 850 (`frb_generated*.dart`) and the
generated Rust loses 225.

Per step, what the step is:

1. **Order and names** (`47bea39f`). The audit's `ordering-fix.patch`,
   `ordering-unit-test.patch` and `member-names-fix.patch` as they stand, plus
   `FakeContact({peerId})` so a contact's id can differ from its peer id, and two
   dialog tests that use one. Both dialog tests fail without the fix.
2. **Prompts** (`c5c7cb73`). `IncomingCall { prompt_id, peer_id, ringtone }`,
   `IncomingCallClosed { prompt_id }`, `OpenPrompts`/`ClosedPrompt` in the core,
   `answer_call(prompt_id, accept) -> bool` on both facades, and the five offer-ending
   arms of `negotiate_incoming_call` closing the prompt first and honouring an answer
   that got in. Both prompt events go through the dispatcher, so they keep order.
3. **One handler** (`54cb4290`). `CoreEvent`, `EventHandler`, video and statistics
   through the dispatcher (each forwarder waits for the answer of its event, so a
   stalled frontend still holds one), the `CoreCallbacks` trait, `FlutterCallbacks`,
   `NativeCallbacks`, both statistics callbacks and the `C` parameter gone,
   `TelepathyHandle<H>`. `Chat` carries plain `ReceivedChat` data (see corrections).
4. **No mirror** (`3e3d1bac`). `native.rs` deleted, the CLI holds
   `Arc<TelepathyHandle<StallingAudioHost<H>>>`, `start_manager` and
   `start_manager_and_wait` take `&self`, `ManagerHandle::start` takes its task lock
   behind its early returns. The `native` feature stays (it selects the spawner).

## Corrections to the design

1. **The design's `EventAnswer` drops the error.** It is typed
   `Pin<Box<dyn Future<Output = ()>>>`, but the text also says "keep per-event
   answers" and "returned as an error per event, as today". The prototype uses
   `Result<(), EventError>`. That error is load-bearing: a prompt the frontend could
   not show (`IncomingCall` answered with `Err`) is declined at once by the
   dispatcher, which keeps the system test `crashed_accept_prompt` under its 5 s
   bound and the browser test's "did not accept" message. Without it the caller waits
   the full 10 s deadline for every failed prompt.
2. **"The deadline covers silence" is right, "no prompt task" needs the decline
   above.** See 1.
3. **`Chat(CoreEvent)` cannot carry `ChatMessage`.** FRB makes an enum opaque when a
   variant holds an opaque type, so `CoreEvent` became `RustOpaque` and Dart could
   not pattern-match it. The design's step 6 (`ReceivedChat`) had to be pulled into
   step 3. `call_id` is left out (it belongs with call ids).
4. **`ChatAttachment` collides.** `lib/models/chat_entry.dart` already has a
   `ChatAttachment` (the row's file record). The wire type is `ChatFile`.
5. **API-02's size is wrong.** "Rust removes 110 to 150 lines and adds 50 to 70": measured
   +640 −386 production Rust for step 2 alone. The registry, the two dispatcher
   observations, the per-arm close-and-honour logic, the Flutter `deliver`/`notify`
   split and the CLI's peer lookup are what the estimate left out.
6. **Step 3's size is close.** The design's "about 410 removed, 130 to 150 added" for
   the whole target: step 3 measured +486 −732, and steps 2 to 4 together net −135
   production Rust. The generated code did not shrink overall (see table) because
   the sealed class is large.
7. **`IncomingCall.peer_id`, not the design's first `contact_id`.** The core's only
   use of `contact.id` was the prompt; Dart now looks the contact up with
   `contactWithPeerId`, so the core no longer needs `contact.id` at all.
8. **The Flutter binding needs no lock.** With one handler the dispatcher calls the
   Dart function once per event in turn; `Arc<Mutex<dyn Fn>>` became `Arc<dyn Fn>`.
9. **A handler that fails on a non-prompt event is only logged** (`frontend_callback_failed`),
   as `notify` did.

## Tests changed, and why

Deliberate behaviour changes (each test pins the new behaviour):

- `race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot`
  (core integration). Was: wait for `session_error_recoverable`, assert slot idle.
  Now: wait for the caller's `CallEnded("… did not accept the call", remote)` within
  5 s, assert slot idle. The decline path no longer raises a session error.
- `stalled_chat_output_holds_back_chat_and_nothing_else` (CLI unit). Drives
  `CoreEvent::Chat(ReceivedChat)` through `Hub::event_handler` instead of
  `NativeCallbacks::message_received`; asserts the same output order.
- The integration harness answers prompts through the handle: `ClientHarness.telepathy`
  is behind an `Arc`, `PromptAnswers::bind` installs a `Weak`-based answerer after
  `started_handle` builds the handle, and `PendingAcceptProbe::accept` calls
  `answer_call`. A prompt with a probe hook is answered only by the probe; a recorder
  without a hook accepts at once (as `get_accept_handle: None` did).
- `RecordingCoreCallbacks` became `RecordingEvents` with one `on_event`; the
  `Observe` hooks are unchanged except chat (`ReceivedChat`).
- Dart chat tests build `ReceivedChat` through `test/widgets/chat/support/received_chat.dart`;
  `FakeChatMessage` remains only for sent messages. `messageReceived` returns the
  save future and the tests await it instead of polling `clearAttachments`.
- `ChatEntry` holds `text`, `time`, `sent` instead of a `ChatMessage`; the three
  tests that built one from `FakeChatMessage` build it from fields.

New tests: `an_answer_that_arrived_before_the_close_counts`,
`an_answer_after_the_close_is_refused` (prompts.rs),
`a_video_event_waits_for_the_frontend_to_answer_the_one_before`
(frontend_events.rs), `the edit dialog names members who are contacts`
(contact_room_dialogs_test.dart), the audit's ordering unit test, and the
changed `add room adds the contact picked in the Contact select` now uses
distinct ids.

## Checks run on the final tree (`3e3d1bac`)

Logs: `phase3/proto-events/logs/final-checks.log`, `step3-integration.log`.

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --locked -- -D warnings` (all packages) and
  `--all-targets` for core and CLI with `integration-testing,native`: clean.
- Main Rust suite: 480 passed, 2 skipped.
- Core integration suite, `--retries 0`: 256 passed, 2 slow, 0 failed (56 s).
- CLI: 31 passed.
- `flutter analyze --fatal-infos --fatal-warnings`: no issues.
- `flutter test test` after building the debug library: 582 passed, 2 skipped.
- End to end, the audit's `test/audit/*` (real `main()`, real library, public relays;
  applied uncommitted and removed again): `accept_expired_test`,
  `accept_withdrawn_test`, `chat_held_test`, `chat_free_test`, `member_names_test`
  pass at step 2 and at step 3 (`logs/step2-*.log`, `logs/step3-*.log`). The four
  `Shell: Error in dart_fn_handle_output` lines in `accept_expired` are in the
  base run's log too (superseded session statuses whose Dart reply arrives after
  the delivery was abandoned).
- Unit tests: 267 passed with `native` (268 before the `native.rs` tests went).

Not run: the system tests (Docker), `--stress-count 10`, the wasm build.

## Regressions found and fixed during the work

- Step 2 left the `call::controller` unit tests' prompts unanswered (the native
  test callbacks had auto-accepted; the new `incoming_call` hook did not). They
  were not run in step 2 and failed at its HEAD; fixed in step 3 by answering the
  prompts the handler opens through `handle.events`.
- Step 3's first `RecordingEvents` auto-accepted prompts that had a probe hook;
  seven `accepted_offers` tests caught it ("the replayed offer must not be answered
  for the user").

## What remains

- Design steps not in this task: importable Dart handlers (`BackendEvents`), the
  failed-restart Dart fix, call ids on call events, `ReceivedChat.call_id`, the call
  snapshot, settings as values, dead exports.
- The CLI's `message_received` JSON changed: `receiver` (which held the local
  identity for a received message) is now `peer` (the sender), and `time` is the
  shown time instead of RFC 3339. The system tests read only `text`; docs/CLI.md is
  updated. `list_devices` still answers `supported: false`, with a reason that no
  longer names a removed type.
- `internal/callbacks.rs` now holds `EventHandler`, `EventAnswer`, `OpenPrompts`
  and nothing callback-shaped; rename on touch.
- `lib.rs` still carries `#[allow(clippy::type_complexity)]` for the generated
  decoder, with a comment about the accept callback.
- The web build was not compiled (no wasm target here).

## Judgement: what is worth merging

- **Step 1: merge now.** Two reproduced bugs, 82 lines, no API change, and the
  dialog tests now exercise the real identity split.
- **Step 2: merge, on its own.** It closes the reproduced late-Accept defect and
  removes the prompt task, the `Notify`/`FrontendNotify` pair and the `JoinError`
  branch. It costs more Rust than the design predicted (net +254 production), most
  of it the registry and the per-arm close logic that the bug class needs. The
  API change is small (`FlutterCallbacks` gains two callbacks, loses one;
  `answer_call` added).
- **Step 3: merge after step 2 has landed, as its own review.** It deletes the
  trait, both callback structs, the generic parameter and two forwarders, and
  gives one order for every kind. It is the largest diff (30 Rust files, generated
  +1961 −1503) and it pulls the `ReceivedChat` model change into Dart
  (`ChatEntry`), which is a user-visible path. All suites pass, including the
  end-to-end chat tests. A reviewer should look at `chat_controller.dart` and the
  `ChatEntry` change specifically.
- **Step 4: merge with or after step 3.** Low risk, mechanical, and it removes a
  `&mut self` from the Flutter binding's `start_manager` (no more opaque write
  lock) and the CLI's `RwLock`. The CLI JSON is unchanged by this step.

## Reproducing the end-to-end runs after step 3

`repro-tests.patch` plus `full_stack-for-prototype.diff` apply as they are at step 2.
At step 3 and later, `test/audit/full_stack.dart` takes the `onEvent` form below in
place of the `FlutterCallbacks(...)` argument of the scripted peer, and the four
`entry.message.text` in `chat_held_test.dart`, `chat_free_test.dart` and
`failed_restart_test.dart` become `entry.text`:

```dart
      onEvent: (CoreEvent event) async {
        switch (event) {
          case CoreEvent_Call(:final field0):
            note('$name hears $field0');
            callStates.add(field0);
          case CoreEvent_Manager(:final field0):
            manager = field0;
          default:
        }
      },
```

Run one file at a time with `run.sh` from the patch (ALSA null config, library from
`rust/target/debug`); a run needs internet access for the public relays.
