---
title: Mutation and stress campaign, calls and sessions
date: 2026-12-27
module: telepathy-core
tags: [mutation-testing, stress, call-slot, session, negotiation, control-stream, chat, scripted-peer]
problem_type: test-audit
---

# Mutation and stress campaign: calls and sessions

Base `a485f97b`, branch `codex/msc-calls`. Scope: every file in
`rust/telepathy-core/src/internal/call/` and `internal/session/`, `internal/messages.rs` and
`internal/error.rs`, with their unit tests and the `call/`, `session/`, `chat.rs`,
`contact_removal.rs` and `scripted_peer.rs` parts of `tests/core_integration_test/`.

Ten production bugs were reproduced and fixed. Each has a test that failed on the code it was
written against. The other commits add tests for behavior that no test failed on. Three flaky
tests are explained: the rooms area fixed one on its branch, and the other two are fixed here.

| ID | Kind | Severity | What | Status |
|---|---|---|---|---|
| [MS-CALLS-01](#ms-calls-01) | bug | medium | Chat or video of the previous call ends the caller's next offer | fixed, `39d83e1b` |
| [MS-CALLS-02](#ms-calls-02) | bug | low | A callee that keeps writing keeps the caller's offer open past its deadline | fixed, `2d8dde21` |
| [MS-CALLS-03](#ms-calls-03) | bug | low | A second offer read while a prompt is open gets no answer | fixed, `41a80298` |
| [MS-CALLS-04](#ms-calls-04) | bug | medium | A caller that gives an offer up by itself leaves the callee ringing or in a call | fixed, `0e432693` |
| [MS-CALLS-05](#ms-calls-05) | bug | medium | A caller that keeps writing during its own prompt hides the user's answer and a stop | fixed, `2fe435bf` |
| [MS-CALLS-06](#ms-calls-06) | weak test | low | The control queue's limit was tested megabytes past it and against its own constant | fixed, `bef7250b`, `4918fe55` |
| [MS-CALLS-07](#ms-calls-07) | weak test | low | Nothing read what follows the end of a call the peer gave way to | fixed, `226879e8` |
| [MS-CALLS-08](#ms-calls-08) | missing test | low | The setup deadline of an accepted call and the wait for a replaced session's call | fixed, `93f07d3b`, `d12f6628` |
| [MS-CALLS-09](#ms-calls-09) | missing test | low | Error classification, goodbye reasons, audio header limits and message output | fixed, `c453d863`, `34b9d8db` |
| [MS-CALLS-10](#ms-calls-10) | missing test | low | Session state: crossing goodbye, call port, start permit, stop, primary path, log limit | fixed, `86a5ba70`, `51241c76`, `e9f6f010` |
| [MS-CALLS-11](#ms-calls-11) | missing test | low | Call slot rules that only integration tests reached | fixed, `5bfc8ad4`, `d12f6628` |
| [MS-CALLS-12](#ms-calls-12) | missing test | low | Chat limits at their boundaries, the answer to a closed video command, the bound on finishing the writer | fixed, `dd0561b2`, `99dda182` |
| [MS-CALLS-13](#ms-calls-13) | bug | medium | A call that ends on a message this side cannot read leaves the peer in the call | fixed, `5200d9e0`, second test in `4b5e9f8b` |
| [MS-CALLS-14](#ms-calls-14) | bug | low | A prompt that closes on a message nobody expects leaves the caller ringing | fixed, `4af53755` |
| [MS-CALLS-15](#ms-calls-15) | weak test | low | No test read what the user is told when a session goes away under a call | fixed, `2ab085c0` |
| [MS-CALLS-16](#ms-calls-16) | missing test | low | How often a refused dial is tried, and how a relayed session is shown | fixed, `95b9a9f4` |
| [MS-CALLS-17](#ms-calls-17) | weak test | low | Rules of the negotiation that no scripted peer had tried | fixed, `1dca30c5`, `9691c172`, `3487fd47`, `f6206bbb` |
| [MS-CALLS-18](#ms-calls-18) | weak test | low | Branches inside `select!` that no mutation tool reaches and no test failed on | fixed, `c607f373`, `867d01df` |
| [MS-CALLS-19](#ms-calls-19) | flaky test | low | `the_later_leg_of_a_rejoined_member_is_retired_when_its_output_ends` depends on which of two cleanups the room controller runs first | fixed by the rooms area, `124aa422` (MS-ROOMS-12) |
| [MS-CALLS-20](#ms-calls-20) | missing test | low | Nothing read that a removed contact's session ends without a status | fixed, `bc4b006b` |
| [MS-CALLS-21](#ms-calls-21) | flaky test | low | `race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot` counted the call's end as older than the call | fixed, `59e9e5c9` |
| [MS-CALLS-22](#ms-calls-22) | bug | low | A goodbye with a reason for the previous call ends the user's next call | fixed, `9cf5578d`, `511481a3`, `06e1fe0d` |
| [MS-CALLS-23](#ms-calls-23) | missing test | low | Lines that no test ran, and `select!` bodies without a mutant | fixed, `718e5ce1` |
| [MS-CALLS-24](#ms-calls-24) | bug | medium | A block or a removed contact tells a peer that is in the call that its session stopped, and the peer holds the call for up to ten seconds | fixed, `b57a1d1d`, `c80b51af`, `e9eb4fb7` |
| [MS-CALLS-25](#ms-calls-25) | bug | medium | A peer that was killed and started again cannot call a contact with the lower key until the contact's transport has given up the old session, about half a minute | fixed, `6dbb8b32`, `b5986591` |
| [MS-CALLS-26](#ms-calls-26) | bug | medium | Closing a browser tab during a call leaves the other side in it for half a minute | fixed, `411bbca5` |
| [MS-ROOMS-19](#ms-rooms-19) | flaky test | low | `a_start_is_refused_while_the_contacts_only_session_finishes` took a log line for the end of a session | fixed, `d1e17dbd` |

Solutions: [waiting offer](../../solutions/runtime-errors/waiting-offer-misreads-what-the-callee-writes-2026-12-27.md)
for MS-CALLS-01, 02 and 04,
[open prompt](../../solutions/runtime-errors/open-prompt-drops-an-offer-and-misses-the-answer-2026-12-27.md)
for MS-CALLS-03 and 05,
[unexpected message](../../solutions/runtime-errors/unexpected-message-ends-a-call-or-prompt-and-tells-nobody-2026-12-28.md)
for MS-CALLS-13 and 14,
[goodbye with a reason](../../solutions/runtime-errors/goodbye-with-a-reason-for-the-previous-call-ends-the-next-one-2026-12-28.md)
for MS-CALLS-22,
[block during a held answer](../../solutions/runtime-errors/block-during-a-held-answer-leaves-the-peer-holding-the-call-2026-12-29.md)
for MS-CALLS-24, and
[restarted peer](../../solutions/runtime-errors/restarted-peer-waits-behind-its-dead-session-2026-12-29.md)
for MS-CALLS-25.

## Baseline

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test \
  --features integration-testing -j 4 --retries 0 --no-fail-fast
```

At `a485f97b`: 345 tests run, 345 passed (2 slow), 284 s.

## Mutants

`cargo mutants --list --json --diff` (cargo-mutants 27.1.0) lists the mutants of `error.rs`,
`messages.rs`, `call/` and `session/`. A build for each one takes about two minutes on the shared
machine, so the passes below use one build that holds every mutant as a branch on the `MUTANT`
variable, made with the tool of the rooms area. A mutant goes through these stages until a test
fails:

1. The unit tests of `telepathy_core`, without the video, media and Flutter modules and five slow
   tests, with 45 s for the whole run.
2. The integration tests of `call::`, `session::`, `chat::` and `contact_removal::` that reach the
   mutant, fastest first. A run without a mutant recorded which test reaches which mutant. A
   failing test counts only when it passes twice without the mutant.
3. The integration tests of the other groups that reach it (second pass only).
4. One build each, by hand, for what the combined build cannot hold: eight mutants in constants
   and one that removes a struct field.

A mutant counts as unviable when the compiler reports an error inside it. Twelve of them replace
`&&` with `||` in a let chain, which Rust does not allow, and the others return `Default::default()`
for a type without one or multiply two durations.

First pass, at `4918fe55` (the tests as they were before the survivors were looked at):

| File | generated | caught | missed | timeout | unviable | open |
| `call/chat.rs` | 21 | 21 | 0 | 0 | 0 | 0 |
| `call/controller/mod.rs` | 32 | 9 | 11 | 0 | 12 | 0 |
| `call/port.rs` | 19 | 10 | 1 | 0 | 8 | 0 |
| `call/slot.rs` | 173 | 126 | 11 | 0 | 36 | 0 |
| `error.rs` | 48 | 27 | 5 | 0 | 16 | 0 |
| `messages.rs` | 28 | 24 | 0 | 0 | 4 | 0 |
| `session/bootstrap.rs` | 7 | 4 | 1 | 0 | 2 | 0 |
| `session/connect.rs` | 18 | 10 | 7 | 0 | 1 | 0 |
| `session/control_reader.rs` | 9 | 6 | 1 | 0 | 2 | 0 |
| `session/control_writer.rs` | 25 | 25 | 0 | 0 | 0 | 0 |
| `session/idle.rs` | 24 | 14 | 5 | 1 | 4 | 0 |
| `session/mod.rs` | 63 | 50 | 4 | 0 | 9 | 0 |
| `session/negotiation/crossing.rs` | 21 | 16 | 0 | 0 | 5 | 0 |
| `session/negotiation/incoming.rs` | 32 | 19 | 4 | 0 | 9 | 0 |
| `session/negotiation/mod.rs` | 12 | 5 | 3 | 0 | 4 | 0 |
| `session/negotiation/outgoing.rs` | 47 | 24 | 13 | 0 | 10 | 0 |
| `session/room_handshake.rs` | 5 | 5 | 0 | 0 | 0 | 0 |
| `session/unexpected_messages.rs` | 9 | 8 | 1 | 0 | 0 | 0 |
| total | 593 | 403 | 67 | 1 | 122 | 0 |

The only timeout is a session loop that no longer ends on a transport error, which hangs a unit
test.

Second pass, at `f6206bbb`:

| File | generated | caught | missed | timeout | unviable | open |
| `call/chat.rs` | 21 | 21 | 0 | 0 | 0 | 0 |
| `call/controller/mod.rs` | 33 | 14 | 7 | 0 | 12 | 0 |
| `call/port.rs` | 19 | 10 | 1 | 0 | 8 | 0 |
| `call/slot.rs` | 173 | 126 | 11 | 0 | 36 | 0 |
| `error.rs` | 48 | 27 | 5 | 0 | 16 | 0 |
| `messages.rs` | 28 | 24 | 0 | 0 | 4 | 0 |
| `session/bootstrap.rs` | 7 | 4 | 1 | 0 | 2 | 0 |
| `session/connect.rs` | 18 | 15 | 2 | 0 | 1 | 0 |
| `session/control_reader.rs` | 9 | 7 | 0 | 0 | 2 | 0 |
| `session/control_writer.rs` | 25 | 25 | 0 | 0 | 0 | 0 |
| `session/idle.rs` | 24 | 14 | 5 | 1 | 4 | 0 |
| `session/mod.rs` | 63 | 51 | 3 | 0 | 9 | 0 |
| `session/negotiation/crossing.rs` | 21 | 16 | 0 | 0 | 5 | 0 |
| `session/negotiation/incoming.rs` | 32 | 22 | 1 | 0 | 9 | 0 |
| `session/negotiation/mod.rs` | 12 | 7 | 1 | 0 | 4 | 0 |
| `session/negotiation/outgoing.rs` | 47 | 29 | 8 | 0 | 10 | 0 |
| `session/room_handshake.rs` | 5 | 5 | 0 | 0 | 0 | 0 |
| `session/unexpected_messages.rs` | 9 | 8 | 1 | 0 | 0 | 0 |
| total | 594 | 425 | 46 | 1 | 122 | 0 |

The mutant that this table counts as missed in `session/bootstrap.rs` is caught by the test of
MS-CALLS-20, which was written after the pass and run against the mutant by hand. That leaves 45
missed, and each has its reason below.

An earlier pass with one build per mutant, at `39d83e1b` and with the unit tests alone, stopped at
464 of 590: 214 caught, 156 missed, 94 unviable.

### Survivors of the first pass

| Outcome | Mutants |
|---|---|
| Caught by a test added since | 22 |
| Equivalent | 22 |
| Compiled for the web build only, or for a transport the app does not use | 16 |
| Behind an arm that no message reaches | 2 |
| Not covered, see below | 5 |

| Where | Mutants | Outcome | Reason, or the test that now fails |
|---|---|---|---|
| `error.rs` 68, `<impl From<Canceled> for Error>::from` | replace <impl From<Canceled> for Error>::from -> Self with Default::default() | other platform | compiled for wasm only |
| `error.rs` 77, `<impl From<wasmtimer::tokio::error::Elapsed> for Error>::from` | replace <impl From<wasmtimer::tokio::error::Elapsed> for Error>::from -> Self with Default::default() | other platform | compiled for wasm only |
| `error.rs` 225, `Error::is_audio_error` | delete match arm ErrorKind::MicrophoneRefused | other platform | compiled for wasm only |
| `error.rs` 353, 356, `CallEndMessage::from_error` | delete match arm ErrorKind::MicrophoneRefused; delete match arm ErrorKind::WasmTimeout(_) | other platform | compiled for wasm only |
| `session/mod.rs` 406, `SessionState::sample_primary_path` | replace + with * | equivalent | a connection in these tests and on a LAN has one path, and the sum and the product of its two byte counts are both positive |
| `session/mod.rs` 407, `SessionState::sample_primary_path` | replace > with >= | equivalent | a path that carried the handshake has more than zero bytes, and with one path there is no tie |
| `session/mod.rs` 420, `SessionState::sample_primary_path` | delete match arm TransportAddr::Relay(relay_url) | test added | `session::lifecycle::a_session_through_a_relay_is_shown_as_relayed_under_the_relays_name` |
| `session/mod.rs` 421, `SessionState::sample_primary_path` | delete match arm TransportAddr::Custom(_) | other platform | the app registers no custom transport, so no path has such an address |
| `call/controller/mod.rs` 114, `DirectCalls<H>::call_handshake` | replace \|\| with && | not covered | both conditions hold together once a replacement has torn the session down; exactly one holds only between the replacement's admission and that teardown, and `answer_accepted_offer` and `may_place` check the same a few awaits earlier |
| `call/controller/mod.rs` 153, `DirectCalls<H>::call_handshake` | replace match guard !error.is_session_stopped() with true | equivalent | `run_direct_call` has no path that returns `SessionStopped`, so the guard never sees one |
| `call/controller/mod.rs` 262, `DirectCalls<H>::run_direct_call` | replace += with *=; replace += with -= | equivalent | changes only the count in the `call_chat_dropped_at_call_end` log line |
| `call/controller/mod.rs` 265, `DirectCalls<H>::run_direct_call` | replace > with == | equivalent | changes only whether `call_chat_dropped_at_call_end` is logged. The first pass counted it as caught on a failure of `a_peer_cannot_fill_the_trace_with_unexpected_messages` that the second pass did not repeat |
| `call/controller/mod.rs` 265, `DirectCalls<H>::run_direct_call` | replace > with <; replace > with >= | equivalent | changes only whether `call_chat_dropped_at_call_end` is logged |
| `call/controller/mod.rs` 572, `session_stopped_notice` | 4 mutants | test added | `call::slot::tests::a_call_that_ends_without_its_session_tells_the_user_that_the_session_stopped` |
| `call/port.rs` 142, `CallPorts::open_port` | replace \|\| with && | equivalent | the port lookup that follows finds a port only for the active call's id on that peer's session, so it returns `None` in every case the slot check does |
| `call/slot.rs` 365, `Current::take_ringing` | replace match guard ringing == id with true | equivalent | both callers have checked under the same lock that the call `id` rings |
| `call/slot.rs` 534, 535, 539, `CallSlot::install_web_input` | 4 mutants | other platform | compiled for wasm only |
| `call/slot.rs` 551, 552, `CallSlot::take_web_input` | delete !; replace CallSlot::take_web_input -> Option<WebAudioWrapper> with None; replace CallSlot::take_web_input -> Option<WebAudioWrapper> with Some(Default::default()) | other platform | compiled for wasm only |
| `call/slot.rs` 560, `CallSlot::web_input_sample_rate` | replace CallSlot::web_input_sample_rate -> Option<u32> with None; replace CallSlot::web_input_sample_rate -> Option<u32> with Some(0); replace CallSlot::web_input_sample_rate -> Option<u32> with Some(1) | other platform | compiled for wasm only |
| `session/bootstrap.rs` 395, `Sessions<H>::initialize_session` | replace && with \|\| | test added | `contact_removal::a_removed_contacts_session_ends_without_a_status` |
| `session/connect.rs` 112, 113, `Sessions<H>::admit_incoming` | replace \|\| with && | equivalent | `admits_incoming` has closed a stranger's connection before the handshake is awaited, and the accept `select!` and the directory's admission refuse a cancelled iteration or a retired peer |
| `session/connect.rs` 257, 260, `Sessions<H>::open_session` | 5 mutants | test added | `session::lifecycle::a_dial_that_is_refused_every_time_is_given_up_after_five_attempts` |
| `session/control_reader.rs` 62, `ControlReader::forget_held` | replace ControlReader::forget_held with () | test added | `call::offer_protocol::a_withdrawn_offer_buffered_on_a_candidate_never_prompts_once_it_is_forgotten` |
| `session/idle.rs` 141, `Sessions<H>::session_outer` | replace == with != | equivalent | changes only whether `session_room_only_completed` is logged |
| `session/idle.rs` 170, `Sessions<H>::session_outer` | replace && with \|\| | not covered | differs only for an unreadable frame handled between the user's start of a call and the session's pick-up of it, which then ends the call as a stopped session |
| `session/idle.rs` 170, `Sessions<H>::session_outer` | delete ! | equivalent | `DirectoryState::retire` ends the same call with the same notice once the session has finished, at most `FINISH_TIMEOUT` later |
| `session/idle.rs` 170, `Sessions<H>::session_outer` | delete ! | equivalent | `DirectoryState::retire` ends the same call with the same notice once the session has finished, and a peer in the user's room has no call of the user's own |
| `session/negotiation/mod.rs` 105, `Sessions<H>::perform_call_handshake_dispatch` | replace match guard error.is_session_stopped() with false | not covered | `call_handshake` returns `SessionStopped` only when the session is replaced between the check in `answer_accepted_offer` and the activation |
| `session/negotiation/mod.rs` 120, 121, `Sessions<H>::winning_dial_in_flight` | replace && with \|\|; replace Sessions<H>::winning_dial_in_flight -> bool with true | test added | `call::offer_protocol::offer_protocol_an_answer_is_not_held_for_a_dial_that_would_lose` |
| `session/unexpected_messages.rs` 26, `UnexpectedMessages::log_total` | replace > with >= | equivalent | logs one line more, a total of ten for the ten lines already logged |
| `session/negotiation/incoming.rs` 125, `Sessions<H>::claim_offer` | replace && with \|\| | test added | `call::accepted_offers::an_offer_that_waits_too_long_for_the_replaced_sessions_call_hears_busy` |
| `session/negotiation/incoming.rs` 399, `Sessions<H>::answer_accepted_offer` | replace \|\| with && | equivalent | the wait ends when the winning dial has landed, and its session has torn this one down by then, so both conditions hold together |
| `session/negotiation/incoming.rs` 470, `IncomingNegotiationOutcome::to_step` | delete match arm Self::SessionStopped | test added | `session::negotiation::incoming::tests::an_offer_that_was_over_counts_as_no_leg_and_only_a_stop_ends_the_session` |
| `session/negotiation/incoming.rs` 517, `names_another_offer` | replace match guard message.answered_offer().is_some() with false | test added | `call::accepted_offers::late_answers_to_the_users_own_offer_leave_the_callers_prompt_open` |
| `session/negotiation/outgoing.rs` 175, `Sessions<H>::handle_outgoing_hello_response` | replace match guard is_in_room with false | equivalent | a room leg holds no call, so its end is reported to nobody whichever arm ends it |
| `session/negotiation/outgoing.rs` 273, `Sessions<H>::handle_outgoing_hello_response` | replace match guard is_in_room with false; replace match guard is_in_room with true | unreachable | every message kind has an arm of its own before this one |
| `session/negotiation/outgoing.rs` 90, `Sessions<H>::handle_outgoing_hello_response` | replace \|\| with && | equivalent | the wait ends when the winning dial has landed, and its session has torn this one down by then, so both conditions hold together |
| `session/negotiation/outgoing.rs` 131, 132, `Sessions<H>::handle_outgoing_hello_response` | delete match arm GoodbyeReason::SessionStopped; replace + with - | test added | `call::offer_protocol::offer_protocol_caller_gives_a_callee_whose_session_stopped_half_a_second` |
| `session/negotiation/outgoing.rs` 303, `Sessions<H>::negotiate_outgoing_call` | replace match guard call_slot.current() == CallSlotState::RoomCall with true | equivalent | a room that is active for the peer holds the slot, and without one `early_state` ends the leg silently as well |
| `session/negotiation/outgoing.rs` 345, `Sessions<H>::negotiate_outgoing_call` | delete match arm HelloResponse::SessionStopped | equivalent | every source of this outcome has stopped or replaced the session, so the loop's next turn stops it |
| `session/negotiation/outgoing.rs` 390, `Sessions<H>::offer_call` | replace && with \|\| | test added | `call::accepted_offers::a_call_that_no_session_offered_is_not_withdrawn` |
| `session/negotiation/outgoing.rs` 426, `Sessions<H>::offer_call` | replace < with <= | equivalent | a peer never has the user's own key |
| `session/negotiation/outgoing.rs` 586, `Sessions<H>::step_offering` | replace && with \|\| | test added | `call::offer_protocol::offer_protocol_late_answers_for_an_earlier_offer_leave_the_current_offer_ringing` |
| `session/negotiation/outgoing.rs` 604, `Sessions<H>::step_offering` | replace == with != | not covered | differs only on a session that was replaced and has not been torn down yet |
| `session/negotiation/outgoing.rs` 686, `OutgoingNegotiationOutcome::to_step` | delete match arm Self::SessionStopped | test added | `session::negotiation::outgoing::tests::only_a_negotiation_that_found_its_session_stopped_ends_the_session` |

### Mutants in macro bodies

cargo-mutants does not look into macro invocations. The bodies of `select!` hold most of what the
offer wait, the open prompt, the call controller and the idle loop do, and they had no mutant at
all. 47 mutants were written by hand for them, as branches in one build of a copy of the
final tree, and run like the others against the tests that reach them.

| Mutant | First run | Final tests | Test that fails, or why none does |
|---|---|---|---|
| 9001: offer wait: a session replaced by this side's dial stops without its goodbye | missed | caught | `call::offer_protocol::offer_protocol_an_offer_on_a_session_the_callers_dial_replaced_says_so` |
| 9002: offer wait: a hang-up on a session replaced by this side's dial sends Withdraw, not the replacement goodbye | missed | missed | equivalent: the replacement session sends the `Withdraw` in both cases, so the callee's prompt closes either way |
| 9003: offer wait: a hang-up always sends the replacement goodbye, never Withdraw | caught | caught | `call::accepted_offers::sess_03_a_call_ends_when_the_peer_gave_way_to_an_offer_the_user_withdrew` |
| 9004: offer wait: a hang-up's Withdraw is not marked as sent | caught | caught | `call::accepted_offers::sess_03_a_call_ends_when_the_peer_gave_way_to_an_offer_the_user_withdrew` |
| 9005: offer wait: the deadline sends no Withdraw | caught | caught | `call::offer_protocol::offer_protocol_redriven_offer_keeps_the_callers_first_deadline` |
| 9006: offer wait: every plain goodbye is ignored, not only one that crossed | missed | caught | `call::offer_protocol::offer_protocol_a_goodbye_that_crossed_nothing_ends_the_offer` |
| 9007: offer wait: a crossing goodbye is not ignored | caught | caught | `call::accepted_offers::sess_03_a_call_ends_when_the_peer_gave_way_to_an_offer_the_user_withdrew` |
| 9008: offer wait: a re-driven offer gets a new deadline | caught | caught | `call::offer_protocol::offer_protocol_redriven_offer_keeps_the_callers_first_deadline` |
| 9009: offer wait: a room goodbye ends the leg at once, without the grace | unreached | caught | `call::accepted_offers::a_room_offer_waits_for_the_answer_behind_a_goodbye` |
| 9011: prompt: a stopped session parks the prompt without its goodbye | missed | caught | `call::offer_protocol::sess_01_a_prompt_parked_by_the_callees_dial_tells_the_caller` |
| 9012: prompt: a stopped session gives an acceptance up as if the session were still there | missed | missed | not covered: needs the user's answer in the instant the negotiation leaves |
| 9013: prompt: a SessionStopped goodbye closes the prompt instead of parking it | missed | caught | `call::accepted_offers::a_goodbye_during_the_prompt_gets_no_answer` |
| 9014: prompt: a plain goodbye leaves the prompt open | caught | caught | `call::accepted_offers::a_goodbye_during_the_prompt_gets_no_answer` |
| 9015: prompt: a goodbye does not count as a lost session for an acceptance | missed | missed | not covered: needs the user's answer in the instant the negotiation leaves |
| 9016: prompt: an expired prompt is answered as declined | caught | caught | `call::offer_protocol::offer_protocol_transferred_prompt_keeps_the_callees_first_deadline` |
| 9017: prompt: a prompt the frontend could not show is not answered | caught | caught | `call::negotiation_races::race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot` |
| 9018: setup: a hang-up during the setup is answered as unanswered | unreached | caught | `call::accepted_offers::a_hang_up_while_the_new_sessions_setup_waits_declines_the_offer` |
| 9019: setup: a setup that runs out of time is answered as declined | caught | caught | `call::accepted_offers::a_setup_that_waits_too_long_ends_the_accepted_call_as_unanswered` |
| 9021: controller: a stream error ends the call without expecting a crossing goodbye | unreached | caught | `call::accepted_offers::a_goodbye_that_crosses_a_device_failure_leaves_the_next_call_ringing` |
| 9022: controller: a hang-up does not expect a crossing goodbye | caught | caught | `call::negotiation_races::race_call_negotiation_crossing_hang_up_goodbye_ends_next_call_on_one_side_only` |
| 9023: controller: a stopped session ends the call without a goodbye | caught | caught | `session::stalled_peer::the_goodbye_of_a_shutdown_reaches_the_peer` |
| 9024: controller: an unresponsive frontend ends the call without telling the peer | caught | caught | `frontend::stalled_frontend::frontend_events_chat_flood_ends_call_as_frontend_unresponsive` |
| 9025: controller: a video action is applied for a call that no longer holds the slot | missed | missed | equivalent: the slot keeps an active call until its controller has ended it |
| 9026: controller: a goodbye for a lost session ends the call like a hang-up | caught | caught | `call::accepted_offers::a_call_moves_to_the_replacement_session_without_ending` |
| 9027: controller: any withdrawal ends the call | caught | caught | `call::accepted_offers::a_withdrawal_of_another_offer_leaves_a_running_call_alone` |
| 9028: controller: a HelloAck ends the caller's call too | missed | caught | `call::accepted_offers::a_late_acceptance_leaves_the_call_the_user_placed_running` |
| 9029: controller: chat is queued without waiting for the message before it | caught | caught | `chat::race_protocol_transport_chat_queued_at_hang_up_is_not_flushed_into_the_next_call` |
| 9030: controller: the answered offer's HelloAck during the call sets no crossing goodbye | caught | caught | `call::accepted_offers::sess_03_a_call_ends_when_the_peer_gave_way_to_an_offer_the_user_withdrew` |
| 9031: idle: an offer with an invalid audio header is refused and the session goes on | caught | caught | `session::stalled_peer::a_start_is_refused_while_the_contacts_only_session_finishes` |
| 9032: idle: an offer with an oversized ringtone is refused and the session goes on | unreached | caught | `call::accepted_offers::an_offer_with_an_oversized_ringtone_is_declined_and_ends_the_session` |
| 9033: idle: the goodbye for an accepted void offer expects no crossing goodbye | missed | caught | `call::accepted_offers::sess_03_an_acceptance_of_an_offer_dropped_by_giving_way_is_answered_with_a_goodbye` |
| 9034: idle: a buffered offer takes the registry's deadline, not the one from its arrival | missed | caught | `call::offer_protocol::offer_protocol_offer_that_expired_while_buffered_never_prompts` |
| 9035: idle: a withdrawal recorded for another session is not sent | caught | caught | `call::offer_protocol::offer_protocol_hang_up_while_the_replacement_takes_over_is_always_withdrawn` |
| 9036: idle: a custom ringtone is passed on although the user turned them off | missed | caught | `call::accepted_offers::a_callers_ringtone_reaches_the_prompt_only_while_the_user_allows_it` |
| 9037: idle: the stream-open wait is not ended by a stop | caught | caught | `session::stalled_peer::a_hang_up_ends_a_call_left_to_a_silent_connection` |
| 9041: candidate: an offer read while the predecessor's call runs is not answered with Busy | caught | caught | `session::lifecycle::call_on_deferred_same_identity_candidate_starves_without_reader` |
| 9042: candidate: a withdrawal of the buffered offer leaves its arrival deadline behind | missed | missed | equivalent: an offer that was withdrawn is over whichever deadline is kept for it |
| 9043: candidate: a keep-alive behind a buffered offer is held as its follow-up | unreached | caught | `call::offer_protocol::a_withdrawn_offer_buffered_on_a_candidate_never_prompts_once_it_is_forgotten` |
| 9044: replacement: a session replaced by this side's dial is not marked so | missed | caught | `call::offer_protocol::offer_protocol_an_offer_on_a_session_the_callers_dial_replaced_says_so` |
| 9045: offer wait: the goodbye for an accepted void offer expects no crossing goodbye | added later | caught | `call::accepted_offers::sess_03_an_acceptance_of_a_dropped_offer_gets_its_goodbye_during_the_next_call` |
| 9046: controller: a call torn down before it connected sends no goodbye | added later | caught | `frontend::stalled_frontend::frontend_events_hang_up_during_device_setup_never_emits_connected` |
| 9047: handshake: the goodbye for the user's call that was over before it started expects no crossing goodbye | added later | unreached | not covered: the user would have to hang up between the answer's arrival and the activation |
| 9048: prompt: a prompt that closes by itself is not answered | added later | caught | `call::accepted_offers::ms_calls_14_a_prompt_that_closes_on_an_unreadable_message_answers_its_offer` |
| 9049: prompt: a prompt that closes on a goodbye or a lost session is answered too | added later | caught | `call::accepted_offers::a_goodbye_during_the_prompt_gets_no_answer` |
| 9050: prompt: a prompt that closes on a withdrawal or another offer is answered too | added later | caught | `call::accepted_offers::api_02_an_accept_after_the_caller_hung_up_is_refused` |
| 9051: prompt: a withdrawal of the ringing offer is not recorded | added later | caught | `call::accepted_offers::api_02_an_accept_after_the_caller_hung_up_is_refused` |
| 9052: candidate: a withdrawal read ahead is not recorded | added later | caught | `call::accepted_offers::a_crossing_offer_withdrawn_during_the_setup_is_not_answered` |

A coverage run showed `select!` bodies that this list leaves out (see [MS-CALLS-23](#ms-calls-23)).
Mutants 9053 to 9087 are in them, 34 in all, built and run the same way at `718e5ce1`. The first
run was before the two tests that MS-CALLS-23 names for 9055 and 9069. 28 are caught, five are
equivalent and one is not covered.

| Mutant | First run | Final tests | Test that fails, or why none does |
|---|---|---|---|
| 9053: held answer: a hang-up while the caller holds the answer sends no goodbye | caught | caught | `call::offer_protocol::a_hang_up_while_the_answer_is_held_for_the_apps_dial_tells_the_peer` |
| 9054: held answer: the hang-up is not marked as told, so a withdrawal follows it | caught | caught | `call::offer_protocol::a_hang_up_while_the_answer_is_held_for_the_apps_dial_tells_the_peer` |
| 9055: held answer: a caller whose session was replaced stops without its goodbye | missed | caught | `call::offer_protocol::offer_protocol_an_answer_held_on_a_session_the_callers_dial_replaced_says_so` |
| 9056: replacement wait: a hang-up during the wait ends the call with the goodbye's message | missed | missed | equivalent: the call is over by then, and `CallSlot::settle` finds nothing to end |
| 9057: replacement wait: a goodbye that the replacement supersedes ends the call with its message | missed | missed | equivalent: `DirectoryState::settle` leaves a call that is still dialing to the replacement session |
| 9058: replacement wait: a call left to a candidate ends silently on this session | caught | caught | `call::offer_protocol::offer_protocol_caller_keeps_its_offer_until_a_slow_replacement_arrives` |
| 9059: room offer: the end of the wait after a goodbye is ignored | caught | caught | `call::accepted_offers::a_room_offer_gives_the_member_up_when_no_answer_follows_its_goodbye` |
| 9060: room offer: another goodbye restarts the wait | caught | caught | `call::accepted_offers::a_room_offer_gives_the_member_up_when_no_answer_follows_its_goodbye` |
| 9061: held goodbye: a goodbye with a reason is dropped like a plain one | caught | caught | `call::offer_protocol::ms_calls_22_a_caller_that_gives_up_after_a_held_goodbye_tells_the_callee` |
| 9062: held goodbye: the call ends without the goodbye's reason | caught | caught | `call::offer_protocol::ms_calls_22_a_device_goodbye_that_answers_the_next_call_ends_it_with_its_reason` |
| 9063: held goodbye: a goodbye with a reason ends the offer at once | caught | caught | `call::offer_protocol::ms_calls_22_a_caller_that_gives_up_after_a_held_goodbye_tells_the_callee` |
| 9064: held goodbye: the caller gives the offer up without a Withdraw | caught | caught | `call::offer_protocol::ms_calls_22_a_caller_that_gives_up_after_a_held_goodbye_tells_the_callee` |
| 9065: held goodbye: the offer the caller gave up is not marked void | caught | caught | `call::offer_protocol::ms_calls_22_a_caller_that_gives_up_after_a_held_goodbye_tells_the_callee` |
| 9066: held goodbye: a second goodbye ends the offer at once | caught | caught | `call::offer_protocol::ms_calls_22_more_goodbyes_do_not_extend_the_wait_of_the_first` |
| 9067: held goodbye: the first goodbye's reason is kept | caught | caught | `call::offer_protocol::ms_calls_22_two_goodbyes_and_no_answer_end_the_next_call_with_the_later_reason` |
| 9068: held goodbye: every goodbye restarts the wait | caught | caught | `call::offer_protocol::ms_calls_22_more_goodbyes_do_not_extend_the_wait_of_the_first` |
| 9069: held answer: a callee whose session was replaced answers the offer anyway | missed | caught | `call::lifecycle::accepted_prompt_on_stale_session_aborts_before_hello_ack` |
| 9070: held answer: a callee whose session was replaced stops without its goodbye | caught | caught | `call::lifecycle::accepted_prompt_on_stale_session_aborts_before_hello_ack` |
| 9071: replacement wait: the wait has no deadline | caught | caught | `call::offer_protocol::offer_protocol_caller_gives_a_callee_whose_session_stopped_half_a_second` |
| 9072: replacement wait: the wait goes on after the call is over | missed | missed | equivalent: the offer wait ends on the hang-up before this wait does, and the session's own use of the wait lasts half a second at most |
| 9073: control writer: the writing goes on after its owner has gone | caught | caught | `internal::session::control_writer::tests::a_dropped_writer_lets_go_of_its_connection` |
| 9075: held call: a call that nobody re-drives never ends | caught | caught | `internal::call::slot::tests::a_carried_call_that_nobody_reads_is_held_until_the_acceptance_ends` |
| 9076: prompt: an unanswered prompt never expires | caught | caught | `call::offer_protocol::offer_protocol_parked_prompt_expires_at_the_offers_first_deadline` |
| 9077: prompt: a prompt the frontend could not show stays open | caught | caught | `call::negotiation_races::race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot` |
| 9078: room leg: a room that ends while its leg is admitted does not end the leg's wait | missed | missed | equivalent: a room that ends answers the admission or drops it, and the leg then leaves on the same signal in its loop |
| 9079: room leg: a goodbye of the member does not end the leg | caught | caught | `call::accepted_offers::a_member_that_rejoins_a_muted_room_hears_it_after_unmute` |
| 9080: room leg: a leg whose room ends leaves without its goodbye | caught | caught | `media::processor_exit::audio_01_room_survives_a_processor_that_fails_after_its_member_left` |
| 9081: dial: a dial goes on after its contact was removed | caught | caught | `contact_removal::contact_removal_with_a_dial_in_flight_then_re_add_connects` |
| 9082: dial: a dial goes on after its manager has stopped | caught | caught | `call::offer_protocol::a_withdrawn_crossing_offer_is_not_answered_once_it_is_forgotten` |
| 9083: accept: a connection is admitted although its manager iteration is over | missed | missed | equivalent: `admit_incoming` checks the iteration itself before it admits |
| 9084: video: an offer that nobody answers never expires | caught | caught | `internal::video::call::tests::unanswered_offer_expires_and_tells_the_peer` |
| 9085: video: the preparation of playback has no deadline | missed | missed | not covered: needs a preparation that outlasts its 15 seconds. The probes in it have limits of 5 and 10 seconds, so only the wait for an earlier share of the same source lasts that long |
| 9086: video: a worker's start has no deadline | caught | caught | `internal::video::call::tests::routed_stream_without_media_obeys_the_session_deadline_or_a_remote_stop` |
| 9087: video: a start is prepared to its end although the call has closed | caught | caught | `internal::call::controller::tests::hang_up_answers_a_blocked_video_start_and_closes_chat` |

## Findings

### MS-CALLS-01

**Chat or video of the previous call ends the caller's next offer.** Bug, medium. Fixed in
`39d83e1b`.

- **Where.** `session/negotiation/outgoing.rs`, `handle_outgoing_hello_response`, the catch-all arm.
- **Mechanism.** A caller that waits for an answer handled every message that was not an answer, a
  goodbye, an offer, a withdrawal or a keep-alive as out of protocol. It ended the call with
  "Received an unexpected message from …" and sent nothing. `SessionState::observe_peer_message`
  already says that chat and video of the previous call can sit ahead of the peer's goodbye, and the
  idle loop skips them. The offer wait did not.
- **Trigger.** The user hangs up and calls the same contact again while the contact's chat or video
  control from the first call is still on its way. A large attachment on a slow link is on its way
  for seconds. The callee then reads the hang-up and the new `Hello` and rings for an offer that the
  caller has dropped without a `Withdraw`. If its user accepts, the caller ignores the `HelloAck`
  as a stale answer and the callee is in a call alone.
- **Reproduction.** `ms_calls_01_messages_of_the_previous_call_leave_the_next_offer_waiting` in
  `call/offer_protocol.rs`, with a scripted callee. At `a485f97b` it failed with
  `the second call connects: [CallEnded("Received an unexpected message from Kwabena Owusu-Ansah", true)]`.
- **Fix.** `Chat` and `Video` are skipped during the offer wait like `KeepAlive`, and logged at most
  ten times per session.

### MS-CALLS-02

**A callee that keeps writing keeps the caller's offer open past its deadline.** Bug, low. Fixed
in `2d8dde21`.

- **Where.** `session/negotiation/outgoing.rs`, `offer_call`, the read wrapped in `timeout`.
- **Mechanism.** The deadline was `timeout(deadline - now, io.recv.next())`. Tokio's `timeout` polls
  the wrapped future first and looks at the timer only when that future is pending. While the
  reader always has a message that keeps the wait going (a keep-alive, an answer for another offer,
  a withdrawal), the deadline never fires.
- **Trigger.** A contact that writes such messages faster than the caller handles them. The user's
  call keeps ringing until the user hangs up. The hang-up and the session's stop are branches of
  their own and still work.
- **Reproduction.** `ms_calls_02_an_offer_expires_while_the_callee_keeps_writing`. From one second
  before the deadline a scripted callee writes `Busy` for another offer, frame by frame, and the
  offer has to end within 600 ms of its deadline. With `outgoing.rs` of `39d83e1b` it failed in 5 of
  5 runs, and at `889d56e3` it passed in 10 of 10. The first version of the test wrote keep-alives
  for the whole window and allowed 1.5 s. It failed in 2 of 5 runs at `39d83e1b`
  (`the offer is still open after 14.5 s` and `13.6 s`).
- **Fix.** The deadline is a `select!` branch of its own. The branches are polled in random order,
  so the deadline is reached within a few messages.
- **Limit.** A frame that is ready at the same poll as the deadline is left in the stream half the
  time and read by the idle loop as a stale answer. A callee answers at least two seconds before
  the caller's deadline, so this needs an answer written about twelve seconds after the offer.

### MS-CALLS-03

**A second offer read while a prompt is open gets no answer.** Bug, low. Fixed in `41a80298`.

- **Where.** `session/negotiation/incoming.rs`, `await_answer`, the catch-all arm.
- **Mechanism.** A `Hello` for another offer counted as out of protocol. `await_answer` closed the
  prompt and returned, and the `Hello` it had read was gone. Its caller waited for its own deadline.
  The call slot treats the same input as "the peer moved on to another offer" when the prompt is
  parked.
- **Trigger.** A caller that sends a new offer on the same session without withdrawing the last one.
  Before MS-CALLS-01 and MS-CALLS-04 were fixed the app did that after an offer wait that ended on
  an unexpected or unreadable message. After them, only a caller of another version does.
- **Reproduction.** `ms_calls_03_an_offer_that_follows_an_open_prompt_asks_the_user` in
  `call/accepted_offers.rs`. With `incoming.rs` of `a485f97b` the second prompt never opens and the
  test ends at nextest's 60 s limit.
- **Fix.** The prompt still closes. The `Hello` goes back to the `ControlReader` (`put_back`) and
  the idle loop negotiates it next. The prompt pause counts the closed prompt.

### MS-CALLS-04

**A caller that gives an offer up by itself leaves the callee ringing or in a call.** Bug, medium.
Fixed in `0e432693`.

- **Where.** `session/negotiation/outgoing.rs`, the `HelloAck` arm of
  `handle_outgoing_hello_response` and the read error in `offer_call`.
- **Mechanism.** Two ends of the offer wait said nothing useful to the callee.
  - A `HelloAck` with an audio header outside the limits made the caller send `Reject` with its own
    offer id. The callee answers only once its call is active, and its controller logs a `Reject`
    as unexpected and goes on.
  - A message the caller could not decode ended its call with an error and sent nothing. The
    callee's prompt stayed open, and an accepted prompt answered an offer the caller no longer had.
- **Trigger.** A callee whose frontend set `residual_bits` outside 2 to 8 (see
  [Handed over](#handed-over)), or a peer of a version with a message this build cannot read.
- **Reproduction.** `ms_calls_04_a_caller_that_refuses_an_answer_withdraws_its_offer` and
  `ms_calls_04_a_caller_that_cannot_read_the_callee_withdraws_its_offer`. At `41a80298` the scripted
  callee read `[Reject { offer_id, reason: Declined }]` and `[]` where `[Withdraw { offer_id }]` is
  expected.
- **Fix.** Both send `Withdraw` for the offer. A prompt closes on it, and a controller that answered
  the offer ends its call on it.

### MS-CALLS-05

**A caller that keeps writing during its own prompt hides the user's answer and a stop.** Bug,
medium. Fixed in `2fe435bf`.

- **Where.** `session/negotiation/incoming.rs`, `read_prompt_interruption` inside the `select!` of
  `await_answer`.
- **Mechanism.** Withdrawals and answers that name another offer leave the prompt open.
  `read_prompt_interruption` skipped them in a loop of its own, inside the branch that reads the
  stream. While the caller kept such a message ready, that branch never returned, so the `select!`
  did not poll the user's answer or the session's stop again.
- **Trigger.** A contact calls and then writes `Withdraw` or `Busy` for other offer ids frame after
  frame. The user's Accept is not answered, and a shutdown, restart or contact removal waits until
  the contact pauses. Only a contact can do this, and only for as long as it keeps writing.
- **Reproduction.** `ms_calls_05_an_accept_is_answered_while_the_caller_keeps_writing` and
  `ms_calls_05_a_shutdown_finishes_while_the_caller_keeps_writing`. At `75f9ed7c` both failed in 5 of
  5 runs: no `HelloAck` within 1.5 s of the accept, and shutdowns that took 3.9 s to 4.4 s. At
  `2fe435bf` both passed in 5 of 5 runs.
- **Fix.** The `select!` is inside the loop and runs again after every message. It is `biased`, so
  the answer and the stop are polled before each read.
- **Note.** Large buffered writes did not starve the reader in the same way (6 of 6 runs passed with
  40 KiB writes against the old code), because flow control delivers them in bursts with gaps.
  `write_without_pause` in `scripted_peer.rs` therefore flushes every frame.

### MS-CALLS-06

**The control queue's limit was tested megabytes past it and against its own constant.** Weak
test, low. Fixed in `bef7250b` and `4918fe55`.

`the_largest_chat_and_offer_may_wait_and_anything_past_them_ends_the_session` overshoots
`MAX_WAITING_BYTES` by a second 4 MiB offer, so `>` to `>=` and every change to the constant
passed. `the_largest_chat_and_offer_and_64_kib_may_wait_and_not_a_frame_more` queues exactly
12 MiB + 64 KiB as a written-out number, moves the peer's progress by one frame and checks that the
next frame is refused and not queued. `a_position_is_written_once_the_peer_took_that_many_bytes`
covers `written` and `drained`, which had no unit test.

### MS-CALLS-07

**Nothing read what follows the end of a call the peer gave way to.** Weak test, low. Fixed in
`226879e8`.

`sess_03_a_call_ends_when_the_peer_gave_way_to_an_offer_the_user_withdrew` asserted only the user's
call states, so deleting `expect_crossing_goodbye` in the controller's `HelloAck` arm changed
nothing. The test now places the next call, sends the goodbye with which the peer answers the
acceptance of its dropped offer, and checks that the new call still starts.

### MS-CALLS-08

**The setup deadline of an accepted call, and the wait for a replaced session's call.** Missing
tests, low. Fixed in `93f07d3b` and `d12f6628`.

- `a_setup_that_waits_too_long_ends_the_accepted_call_as_unanswered`: the setup of an offer taken
  over by a new session waits for the device that the first session's setup still holds, and ends
  after `HELLO_TIMEOUT` with `Reject(Unanswered)` and "The connection timed out".
- `an_offer_that_waits_too_long_for_the_replaced_sessions_call_hears_busy`: the call on the
  replaced session cannot stop, because its microphone does not close. The offer on the new session
  hears `Busy` after `SUPERSEDED_CALL_RELEASE_TIMEOUT`, and no sooner. With the wait at 20 s the
  test read no answer, and with the wait skipped it read `Busy` at once.

The deadline of a setup that follows a prompt is the offer's own. On native builds that setup
blocks its thread, so the deadline is only looked at once the setup returns. No native test can
make it fire, see [Not covered](#not-covered).

### MS-CALLS-09

**Error classification, goodbye reasons, audio header limits and message output.** Missing tests,
low. Fixed in `c453d863` and `34b9d8db`.

`is_session_critical`, `is_session_stopped`, `is_audio_error`, `is_retired`, `Display for Error`,
`GoodbyeReason::is_session_loss`, `From<&Error> for GoodbyeReason`, the limits of `AudioHeader` and
the `Debug` output of a message each survived a mutant that returns a constant. The session loop,
the held call and the peer's view of a failure depend on them.

### MS-CALLS-10

**Session state.** Missing tests, low. Fixed in `86a5ba70`, `51241c76` and `e9f6f010`.

`observe_peer_message`, `call_port`, `close_call_port`, `start_call_requested`, `finished`,
`was_replaced_by_outbound`, the room admission and reconcile generation, `teardown`, `Drop` and
`sample_primary_path` had no unit test. `e9f6f010` adds the limit of ten logged unexpected messages
per session and the offer id that an `Offering` names.

### MS-CALLS-11

**Call slot rules that only integration tests reached.** Missing tests, low. Fixed in `5bfc8ad4`
and `d12f6628`.

`settle` of the user's own call, the notice of a held call that expires, `caller_left`,
`end_ringing`, `PendingAnswer::leave` on a live session, `wait_for_change`, `is_current`,
`own_offer_deadline`, `can_carry_acceptance` on an idle slot and `CallSlotLease`.
`an_offer_of_a_paused_peer_still_closes_the_prompt_it_replaces` covers the peer that moves on to
another offer while its prompts are paused. The prompt that rang closes for the frontend, and the
new offer gets neither a prompt nor the slot.

### MS-CALLS-12

**Chat limits, a closed video command and the bound on finishing the writer.** Missing tests,
low. Fixed in `dd0561b2` and `99dda182`.

`chat_message_fits_frame` was tested at the limit only with one attachment, where smaller metadata
still fit. `chat_is_within_limits` and `VideoCommand::settle_closed` had no unit test, and no unit
test held the stream open past `FINISH_TIMEOUT`.

### MS-CALLS-13

**A call that ends on a message this side cannot read leaves the peer in the call.** Bug, medium.
Fixed in `5200d9e0`.

- **Where.** `call/controller/mod.rs`, `run_direct_call`, the arm for an error of `call_controller`.
- **Mechanism.** A control message that does not decode is no session error, so the session goes
  on. `call_controller` returns the read error, and `run_direct_call` turns it into an ending with
  "The call ended unexpectedly". `call_handshake` sends the error goodbye only for an `Err`, and
  this ending is an `Ok`. Nothing was sent.
- **Trigger.** A peer in a call that writes a control message this build does not know, as a later
  build on the same ALPN can. Its user stays in a call without audio until they hang up. The same
  holds for every other controller error that leaves the session up.
- **Reproduction.** `ms_calls_13_a_call_that_ends_on_an_unreadable_message_says_goodbye` in
  `call/offer_protocol.rs`. At `e9f6f010` the scripted peer read `[]` within two seconds where
  `[Goodbye { reason: 2 }]` is expected.
- **Fix.** The controller's error arm sends `Goodbye` with the error's reason unless the error is
  session-critical, and expects a goodbye of the peer to cross it.
- **Second test.** The reviewer of this branch removed `expect_crossing_goodbye` from the fix and
  the test above still passed, because it reads one frame and starts no other call.
  `ms_calls_13_a_goodbye_that_crosses_the_error_goodbye_leaves_the_next_call_ringing`
  (`4b5e9f8b`) starts the next call, sends the peer's goodbye and then the answer. Without the
  mark the slot is `Idle` where the answered call should be.
- **Found by.** Reading `run_direct_call` for the survivors in `call_handshake`. The randomized test
  of MS-CALLS-01 sends unreadable frames during calls, but only checks the app's own state.

### MS-CALLS-14

**A prompt that closes on a message nobody expects leaves the caller ringing.** Bug, low. Fixed
in `4af53755`.

- **Where.** `session/negotiation/incoming.rs`, `await_answer`, the catch-all arm.
- **Mechanism.** A message the callee cannot decode, and one that is out of protocol while an offer
  rings, end the ringing. The prompt closes for the user and the caller is told nothing, so it
  rings until its own deadline twelve seconds after the offer and then reports "did not respond".
- **Trigger.** As for MS-CALLS-13, a caller that writes something this build does not know.
- **Reproduction.** `ms_calls_14_a_prompt_that_closes_on_an_unreadable_message_answers_its_offer`
  in `call/accepted_offers.rs`. At `3487fd47` the scripted caller read no answer within two seconds.
- **Fix.** The callee answers the offer with `Reject(Declined)` when it closes the prompt by itself.
  It sends nothing after a goodbye or a withdrawal, when the caller moved on to another offer and
  when the session is gone. `a_goodbye_during_the_prompt_gets_no_answer` and
  `ms_calls_03_an_offer_that_follows_an_open_prompt_asks_the_user` fail when either exception is
  dropped.

### MS-CALLS-15

**No test read what the user is told when a session goes away under a call.** Weak tests, low.
Fixed in `2ab085c0`.

`session_stopped_notice` gives the message and the side for a call that ends because its session
stopped: a removed contact, a held call nobody re-drives, an acceptance nobody read, a session
replaced under a running call. 140 integration tests reach it and all four constant replacements
passed, because every one of them matches `CallEnded(..)` without its fields. An empty message
shows no dialog in the frontend. `a_call_that_ends_without_its_session_tells_the_user_that_the_session_stopped`
pins "The session was stopped" and the local side for three of these ends at the call slot.

### MS-CALLS-16

**How often a refused dial is tried, and how a relayed session is shown.** Missing tests, low.
Fixed in `95b9a9f4`.

- `open_session` dials again after an error that is neither a local refusal nor a timeout, up to
  five attempts. All five mutants of the counter passed, and two of them never stop dialing.
  The test that looked closest, `offer_protocol_session_2_peer_is_refused_in_both_directions`,
  ends in the timeout branch and allows one to five attempts.
  `a_dial_that_is_refused_every_time_is_given_up_after_five_attempts` refuses every connection and
  counts four retries and one end.
- No test had a session whose only path is a relay, so the relay arm of `sample_primary_path` was
  never run. `a_session_through_a_relay_is_shown_as_relayed_under_the_relays_name` dials from an
  endpoint without IP transports and reads the status the frontend gets.

### MS-CALLS-17

**Rules of the negotiation that no scripted peer had tried.** Weak and missing tests, low. Fixed
in `1dca30c5`, `9691c172`, `3487fd47`, `f6206bbb`.

| Rule | Test | Mutant it failed on |
|---|---|---|
| A stopped negotiation ends the session's loop, a discarded offer is routine traffic | `only_a_negotiation_that_found_its_session_stopped_ends_the_session`, `an_offer_that_was_over_counts_as_no_leg_and_only_a_stop_ends_the_session` | the `SessionStopped` and `OfferOver` arms of `to_step` removed |
| A `HelloAck` for an offer the caller withdrew gets no goodbye | `offer_protocol_late_answers_for_an_earlier_offer_leave_the_current_offer_ringing`, which now reads what the caller says | `&&` as `\|\|` in `step_offering` |
| A candidate that read the withdrawal of the offer it buffered never prompts for it, also after the callee forgot the offer | `a_withdrawn_offer_buffered_on_a_candidate_never_prompts_once_it_is_forgotten` | `forget_held` removed |
| A caller that hears `Goodbye(SessionStopped)` keeps its offer for half a second | `offer_protocol_caller_gives_a_callee_whose_session_stopped_half_a_second` | the `SessionStopped` arm removed, the grace subtracted |
| Answers to an offer of the user's own leave the peer's prompt open | `late_answers_to_the_users_own_offer_leave_the_callers_prompt_open` | the filter for answers in `names_another_offer` off |
| An answer is not held for a dial of this side that would lose the collision | `offer_protocol_an_answer_is_not_held_for_a_dial_that_would_lose` | `winning_dial_in_flight` always true, its `&&` as `\|\|` |
| A call that ends before any session sent its offer is not withdrawn | `a_call_that_no_session_offered_is_not_withdrawn` | `&&` as `\|\|` in `offer_call` |

### MS-CALLS-18

**Branches inside `select!` that no mutation tool reaches and no test failed on.** Weak and
missing tests, low. Fixed in `c607f373` and `867d01df`.

cargo-mutants skips macro invocations, so the tables under [Mutants](#mutants) say nothing about
the bodies of `select!`. Mutants written by hand for them (see
[Mutants in macro bodies](#mutants-in-macro-bodies)) showed these gaps:

| Rule | Test |
|---|---|
| A session that this side's dial replaced tells the peer so while its offer waits, and the same offer follows on the new session | `offer_protocol_an_offer_on_a_session_the_callers_dial_replaced_says_so` |
| The same while the peer's offer rings | `sess_01_a_prompt_parked_by_the_callees_dial_tells_the_caller` |
| A plain goodbye that crossed nothing ends the offer | `offer_protocol_a_goodbye_that_crossed_nothing_ends_the_offer` |
| A goodbye for a stopped session parks the prompt like one for a replaced session | `a_goodbye_during_the_prompt_gets_no_answer` |
| A hang-up declines a taken-over offer whose setup still waits for the device | `a_hang_up_while_the_new_sessions_setup_waits_declines_the_offer` |
| After the goodbye for an accepted void offer, the peer's own goodbye is expected and does not end the next call | the two `sess_03_an_acceptance_of_…` tests, which now send that goodbye |
| An offer that expired while a candidate held it does not prompt once the callee forgot it | `offer_protocol_offer_that_expired_while_buffered_never_prompts`, which now sends enough later offers to evict the record. It sent four, and the record holds sixteen |
| A keep-alive behind a buffered offer does not end the reading ahead | `offer_protocol_withdrawn_offer_buffered_on_a_candidate_never_prompts` |
| An offer with an oversized ringtone ends an idle session | `an_offer_with_an_oversized_ringtone_is_declined_and_ends_the_session` |
| The prompt carries the caller's ringtone only while the user allows custom ringtones | `a_callers_ringtone_reaches_the_prompt_only_while_the_user_allows_it`. No integration test read the ringtone of a prompt before |
| A late acceptance leaves the call the user placed running | `a_late_acceptance_leaves_the_call_the_user_placed_running` |
| A room offer waits half a second for the answer behind a goodbye of the room's previous generation | `a_room_offer_waits_for_the_answer_behind_a_goodbye`. The room group's `stale_room_goodbye_during_rejoin_negotiation_survives_until_peer_affirms` passed without any wait, and the review of MS-AUDIO-20 replaced it |
| After the goodbye for a device failure, the peer's own goodbye is expected and does not end the next call | `a_goodbye_that_crosses_a_device_failure_leaves_the_next_call_ringing` |

### MS-CALLS-19

**`the_later_leg_of_a_rejoined_member_is_retired_when_its_output_ends` depends on which of two
cleanups the room controller runs first.** Flaky test, low. Fixed by the rooms area in `124aa422`,
where it is MS-ROOMS-12. The stress runs below were made before the areas were merged.

- **Where.** The test is in `call/accepted_offers.rs` and has been there since `8c706f04`, before
  this campaign. What it checks is in `room/controller.rs`.
- **Mechanism.** The test closes the member's connection and waits 30 s for the log line
  `room_output_completed`. Closing the connection ends two things at once: the leg's output task,
  which reports its completion, and the session's room handshake, which sends `Leave`. The
  controller takes both from one `select!`, and whichever comes first retires the leg. Only the
  completion logs `room_output_completed`. After a `Leave` the completion finds no leg and logs
  nothing, so the test waits out its 30 s.
- **Seen.** Once in ten iterations of the stress run at `c607f373` (iteration 3, 31.6 s), not in
  the ten at `f6206bbb`, once in the ten at `867d01df` (iteration 4, 31.8 s), once in the
  reviewer's baseline at `dd0561b2`, and once in 30 runs of the test alone
  (`--stress-count 30 -j 2`, iteration 9). The failing runs at `c607f373` and of the test alone
  logged `room_join_received` for the second leg, then `room_transport_error` and
  `room_connection_cleaned_up`, and no `room_output_completed`.
- **Fix on the rooms branch.** Nothing a peer can do ends a leg's output without ending its
  session, so the test cannot pick the order from outside. `124aa422` renames the test to
  `the_later_leg_of_a_rejoined_member_is_retired_once_with_its_connection`. It waits for the
  second leave the frontend is told, joins a third time and checks that no third leave came. The
  stress runs of this branch keep failing on the old test until the branches are merged.

### MS-CALLS-20

**Nothing read that a removed contact's session ends without a status.** Missing test, low. Fixed
in `bc4b006b`.

`initialize_session` reports `Inactive` for a session that ends as its peer's current one, unless
the peer is a room member the user never saved. The mutant that reads `||` for the `&&` of that
condition survived both passes. For a replaced session it changes nothing, because the directory
drops an `Inactive` while a newer session or dial for the peer exists. It differs for a removed
contact, whose session is no longer in the directory when it ends and has no successor: the
frontend, which took the contact off its list itself, is told `Inactive` for a contact that is
gone. `a_removed_contacts_session_ends_without_a_status` in `contact_removal.rs` removes a
connected contact and reads the last status the frontend got. With the mutant it fails with "the
removed contact's session reported Some(Inactive)". The commit `2359d8ca` of the rooms branch
changes the same condition to read the contact as it is now, and the test holds for it as well.

### MS-CALLS-21

**`race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot` counted the call's end
as older than the call.** Flaky test, low. Fixed in `59e9e5c9`.

- **Where.** `call/negotiation_races.rs`. The test is older than the campaign.
- **Mechanism.** The callee's frontend fails to show the prompt, so the callee declines at once.
  The test started the call, then counted the call states recorded so far and waited five seconds
  for a `CallEnded` after that count. On loopback the decline can be back before the count is
  taken, and the test then waits for an end it has already skipped.
- **Seen.** Once in the stress run at `4b5e9f8b` (iteration 5 of 10): "timed out waiting for
  alice's call ends once bob's prompt fails; states recorded since the baseline: []". The log of
  that run has `accept_prompt_not_shown` 1.7 ms and `call_not_accepted` 2.5 ms after the offer
  was written, so the app did what the test expects.
- **Reproduction.** A pause of 200 ms between `start_call` and the count made the old test fail
  with the same message.
- **Fix.** The count is taken before `start_call`. With the same pause the test passes.

### MS-CALLS-22

**A goodbye with a reason for the previous call ends the user's next call.** Bug, low. Fixed in
`9cf5578d`, `511481a3` and `06e1fe0d`. Found by the review of the merged campaign code, where it
is R4.

- **Where.** `session/negotiation/outgoing.rs`, `offer_call`, the check for a crossing goodbye.
- **Mechanism.** A side that ends a call with a goodbye expects the peer's goodbye for the same
  call to cross it, and the wait for the next offer's answer drops that goodbye. It did so only
  for a goodbye without a reason. One with a reason was read as the answer to the new offer and
  ended the call. The `HelloAck` that followed was logged as `stale_offer_answer_ignored`.
- **Trigger.** Both sides end a call in the same moment, and the peer gives a reason: a message
  neither side can read (since MS-CALLS-13), a device failure, or a frontend that stopped
  answering. The user calls again before the peer's goodbye has arrived.
- **Reproduction.** `ms_calls_22_an_error_goodbye_that_crosses_ours_leaves_the_next_call_ringing`
  and `ms_calls_22_a_device_goodbye_that_crosses_ours_leaves_the_next_call_ringing` in
  `call/offer_protocol.rs`. Before the fix both failed with "the next call must start when the
  peer answers it, and its slot is Idle".
- **Why the goodbye cannot be dropped.** `Goodbye` names no call, and released clients read it as
  it is. A callee whose setup fails after its user accepted answers the offer with
  `Goodbye(AudioDeviceError)` and nothing else, in this code and in v2.11.0. On the wire that
  answer and a goodbye for the previous call are the same message.
- **Fix.** The offer wait holds a crossing goodbye with a reason for half a second, the
  [Goodbye Grace](../../CONCEPTS.md#goodbye-grace) that a room offer already has. An answer to
  the offer in that time is handled as always and the goodbye is forgotten. Without one the call
  ends with the goodbye's reason. A goodbye for a stopped or replaced session keeps the wait it
  had. `ms_calls_22_an_error_goodbye_that_answers_the_next_call_ends_it_with_its_reason` and
  `ms_calls_22_a_device_goodbye_that_answers_the_next_call_ends_it_with_its_reason` check the
  end and its text for a peer that answers as a released callee does.
- **The caller gives the offer up by itself (`511481a3`).** The goodbye can still be the old one
  when the wait ends, with the callee's user about to answer. So the caller follows the rule of
  MS-CALLS-04: it sends `Withdraw` for the offer and marks the offer void.
  `ms_calls_22_a_caller_that_gives_up_after_a_held_goodbye_tells_the_callee` reads the
  `Withdraw`, answers late with `HelloAck` and reads the goodbye that ends the callee's call.
  In `call/accepted_offers.rs`,
  `ms_calls_22_a_prompt_closes_when_the_caller_gives_up_after_the_apps_goodbye` plays that caller
  to the app, whose prompt closes without a word and without a second `CallEnded`.
- **What a released callee does with that `Withdraw`.** v2.11.0 has the core of `a485f97b`
  unchanged. v2.9.1 and v2.10.0 speak `telepathy/session/2`, which this code refuses in both
  directions, so they never read one. At `a485f97b`:

  | The callee is | What the `Withdraw` does | Checked by |
  |---|---|---|
  | idle after its own goodbye for the offer | `CallSlot::withdraw` marks the offer withdrawn in the record of the peer's offers and finds no call and no prompt to end | `ms_calls_22_a_withdrawal_after_the_callees_goodbye_changes_nothing`, run on a copy of `a485f97b` and here |
  | ringing for the offer | closes the prompt | `call_01_control_an_offer_withdrawn_on_its_own_session_frees_the_slot` |
  | in the call it answered the offer with | ends that call as a hang-up of the caller | `a_withdrawal_of_another_offer_leaves_a_running_call_alone`, its last step |
  | in a call for another offer, placed or answered | nothing, the controller logs `call_controller_unexpected_message` | the same test |
  | ringing for another offer | nothing, `stale_offer_withdrawal_ignored` | `offer_protocol_withdraw_closes_only_the_prompt_for_its_offer` |
  | waiting for the answer to an offer of its own | records the withdrawal and waits on | `sess_03_a_withdrawal_of_an_unknown_offer_leaves_the_users_own_call_ringing` |
  | in a room leg with the caller | nothing, read as an unexpected message (by reading `room_handshake.rs`) | not run |

  The five tests named for `a485f97b` passed on a copy of that commit.
- **A second goodbye (`06e1fe0d`).** The review of `511481a3` sent two goodbyes ahead of the
  answer (its F2). The first one was held. The second was read as the answer at once, so the
  call ended without the `Withdraw` and the void mark, and the answer that followed was dropped.
  A goodbye that arrives during the wait now replaces the held one and keeps the first deadline,
  so the wait always ends the same way. `ms_calls_22_two_goodbyes_ahead_of_the_answer_leave_the_next_call_ringing`
  failed at `511481a3` with the slot at `Idle`, and
  `ms_calls_22_two_goodbyes_and_no_answer_end_the_next_call_with_the_later_reason` read no
  `Withdraw`. `ms_calls_22_more_goodbyes_do_not_extend_the_wait_of_the_first` sends a goodbye
  every 200 ms and reads the `Withdraw` while they still come.
- **An answer in the instant the wait ends.** `offer_call` takes the end of the wait and the
  peer's next message from one `select!` without an order. When both are ready the end of the
  wait can win, and the answer is then a late one: the caller has withdrawn the offer and ends
  the callee's call with a goodbye. The review saw this with an answer 499 ms after the goodbye
  (its F3). Every deadline has this edge, and since `511481a3` both sides end cleanly there, so
  the code stays as it is.
- **Mutants.** Eight by hand in the new code, all caught. With the held goodbye dropped, the
  two tests for a goodbye that answers fail, because the call ends only at the offer's deadline.
  With the reason lost at the end of the wait they fail on the text. Without the hold the two
  tests for a crossing goodbye fail as before the fix. Without the `Withdraw`, and without the
  void mark, the test of a caller that gives up fails at the message it waits for. With a second
  goodbye not held, both tests with two goodbyes fail. With the first reason kept, the one
  without an answer fails on the text. With a wait that every goodbye restarts, the test with
  goodbyes every 200 ms reads no `Withdraw`.
- **What stays.** Only an answer within the half second keeps the call. When the callee's user
  takes longer after a stale goodbye, the caller gives the call up with the old reason. The
  callee's prompt closes then, or its call ends, so nobody is left alone in a call. Keeping the
  call needs a goodbye that names its call, which changes the wire format.

### MS-CALLS-23

**Lines that no test ran, and `select!` bodies without a mutant.** Missing and weak tests, low.
Fixed in `718e5ce1`.

A line coverage run of the main and the core integration suite at `75c4b004` left production
lines without a hit in `session/negotiation/outgoing.rs` (40), `session/negotiation/incoming.rs`
(10), `session/mod.rs` (12) and `error.rs` (12). The same run after this commit:
384 of 415 lines ran in `outgoing.rs` (375 before), 282 of 291 in `incoming.rs` (281), 251 of 259 in
`session/mod.rs` (247) and all 179 in `error.rs` (167). Every line of the first run is in the tables below, with the test that runs it now or
the reason why none does. The video files of that run are in [video.md](video.md).

**The report counts some lines wrongly.** A field of a `tracing` macro that calls a function
gets a line of its own in the report and is never counted, also when the event is written. Lines
489 and 606 of `outgoing.rs` and 520 of `incoming.rs` are such fields. A run of
`offer_protocol_late_answers_for_an_earlier_offer_leave_the_current_offer_ringing` under
coverage counted the `info!` at line 602 25,991 times and line 606 never, while its output has
`live_offer.id=` in every one of those events.

`session/negotiation/outgoing.rs`

| Lines | What they do | Result |
|---|---|---|
| 61 | the `match` on the message that answers an offer | the report is wrong: the line is the head of the `match`, and the first arm under it ran 230 times in the second run |
| 97 to 101 | the user hangs up while the answer is held for a dial of the app's own | `a_hang_up_while_the_answer_is_held_for_the_apps_dial_tells_the_peer`: the peer, which is in the call, reads one goodbye, and no withdrawal comes ahead of the next offer |
| 120 | an answer to the user's own offer finds the peer's offer withdrawn | cannot run: `CallSlot::activate` gives that result only for an offer of the peer that the call answers, and this call answers none |
| 121, 271 | the call's start finds its session stopped | not covered: the session has to be replaced between the read of the answer and the activation, which are a few awaits apart and have no gate between them. The same place as the five mutants under [Not covered](#not-covered) |
| 268, 269 | the peer withdraws its crossing offer between the check for that and the activation | not covered: the withdrawal has to arrive on another connection between two turns of the directory. `CallSlot::activate` has a unit test for the decision, and the callee's side of it runs in `a_crossing_offer_withdrawn_before_the_held_answer_leaves_the_users_call` |
| 274 to 286 | a message kind without an arm of its own | cannot run: every kind has an arm before these, and `Withdraw` never comes this far. The compiler needs the arms |
| 300, 301 | the session is stopped when the negotiation begins | not covered: the stop and the user's start have to be ready in the same poll of the session. The lines write a log line and end the session's loop |
| 306, 307, 385, 386 | a room leg whose room is gone when it starts | not covered: the room has to end between the request for the leg and its first step. The lines end the leg without a word. The room group has the gates for a join in flight, and no test of it ends a room there |
| 378 | the user hung up before the offer got its id | not covered: the hang-up has to fall between `may_place` and `own_offer`, two lines apart. It ran once in the 564 offers of the second run and not in the first |
| 420 | the `?` after the `Hello` is queued | not covered: queuing fails only on a connection that is closed, and a session reads that before it gets here |
| 450, 451, 550 | a room offer gives a member up half a second after its goodbye, and a second goodbye does not change that | `a_room_offer_gives_the_member_up_when_no_answer_follows_its_goodbye`: goodbyes every 200 ms, then an answer that joins nothing |
| 469 | the user hangs up on a session that a dial of the app's own has replaced and that has not stopped yet | not covered, and without effect: mutant 9002 sends the `Withdraw` instead, and the replacement session sends it anyway |
| 489, 606 | fields of log events | they run, the report is wrong, see above |
| 630, 631 | a crossing offer for another call on a session that was replaced | not covered: as for 121 |

`session/negotiation/incoming.rs`

| Lines | What they do | Result |
|---|---|---|
| 86 | an offer read by a session that the directory no longer has | not covered: the session has to read the offer after the directory dropped it and before its own loop sees the stop |
| 252, 253 | the session is stopped when the negotiation begins | not covered: as for 300 of `outgoing.rs` |
| 301 | the end of a room leg whose setup ran out of time, which has no call to settle | not covered: a room leg waits for its room's capture plan, so it takes a join whose microphone needs more than ten seconds |
| 325 | the same for a room leg whose setup failed | cannot run: the wait for the capture plan has no failure |
| 312 to 314 | a room leg whose room is gone when its setup returns | not covered: as for 306 of `outgoing.rs` |
| 349 | a call that fails after the callee has answered | `a_callee_whose_speaker_fails_after_its_answer_says_goodbye_with_the_reason`: the caller reads `HelloAck` and then `Goodbye(AudioDeviceError)`, the user hears of it once, and the next offer prompts again |
| 520 | a field of a log event | it runs, the report is wrong |

`session/mod.rs`

| Lines | What they do | Result |
|---|---|---|
| 326, 411 to 414 | fields of `debug!` events | only log, and not at the level the tests log at |
| 391 | a connection that has no path | only logs |
| 432, 433 | a path over a custom transport | cannot run: the app registers none |
| 481 to 485 | the short name of a relay with an IPv6 address or without a host | `relay_identifier_puts_an_ipv6_address_in_brackets_only_before_a_port`, `relay_identifier_of_a_url_without_a_host_is_unknown` |

`error.rs`

| Lines | What they do | Result |
|---|---|---|
| 124 to 128, 161 | an error for a listen address the endpoint refuses, and its text | `a_refused_listen_address_prints_the_endpoints_reason` |
| 146 | the text of a timeout | `from_error_maps_timeout_to_user_facing_copy`, which now reads it |
| 166, 167, 189, 190, 201 | the texts of five more kinds | `an_error_prints_what_went_wrong`, with the five kinds added |

**Mutants.** The table under [Mutants in macro bodies](#mutants-in-macro-bodies) has 34 more,
9053 to 9087. They are in the `select!` bodies that 9001 to 9052 leave out: the answer held for a
dial on both sides, the wait for a replacement session, the room offer's wait, the held goodbye of
MS-CALLS-22, the control writer, the call slot's timers, the room leg, the dial and the accept,
and the four of `video/call/mod.rs`. Two of them showed weak tests:

- No test read what a caller says on a session that its own dial replaced while it held the
  callee's answer (9055). `offer_protocol_an_answer_held_on_a_session_the_callers_dial_replaced_says_so`
  reads `Goodbye(SessionReplaced)` there and the same offer on the new session.
- `accepted_prompt_on_stale_session_aborts_before_hello_ack` accepted any goodbye. A callee that
  answered on its replaced session anyway (9069) said `Goodbye(SessionStopped)`, which gives the
  caller half a second for the next session where `SessionReplaced` gives it the offer's whole
  deadline. The test now reads the reason.

### MS-CALLS-24

**A block or a removed contact tells a peer that is in the call that its session stopped, and the
peer holds the call for up to ten seconds.** Bug, medium. Fixed in `b57a1d1d`. Found by the
review of the merge of the block list into the campaign, where it is Finding 2.

- **Where.** `handle_outgoing_hello_response` and `offer_call` in
  `session/negotiation/outgoing.rs`, `answer_accepted_offer` in
  `session/negotiation/incoming.rs`, and `call_handshake` in `call/controller/mod.rs`.
- **Mechanism.** `TelepathyHandle::block_peer` refuses the peer in the runtime, hangs up and
  removes the peer's session from the directory, one after the other and without a wait.
  `stop_session` for a removed contact has no hang-up, and the directory ends the call in the
  turn that removes the session. A negotiation that found its session stopped or gone from the
  directory wrote `Goodbye(SessionStopped)` and never asked whether the call still existed. That
  goodbye is for a session that was replaced while its call goes on, and a peer that has
  answered then keeps the call for the next session. Three places wrote it. They are the caller
  that holds the callee's answer for a dial of its own, the callee that holds its own answer for
  such a dial, and the start of a call whose answer is read after the call has ended. A fourth
  place said nothing. A caller whose session stopped while its offer waited withdrew the offer
  only when the hang-up won the `select!` over the stop.
- **Why the block cannot wait for the call slot.** A hang-up frees the slot of a call that nobody
  answered at once, before the negotiation has written anything. The review moved
  `await_release` ahead of the disconnect, then retired the peer's scope after it, and read
  `Goodbye(SessionStopped)` both times.
- **Trigger.** The user calls a contact and the contact answers. In the first case the app holds
  the answer, because its own dial to the contact is still connecting and would replace the
  session. It holds it for up to five seconds (`WINNING_DIAL_WAIT`), and the user blocks or
  removes the contact in that time. In the second case no dial is involved. The block comes so
  soon after the answer that the app reads the answer when the call is over. On loopback that is
  0.1 to 0.5 ms after the answer was sent, and over a network it is the time the answer travels.
- **What the peer does.** Probes with a scripted peer, at `50337030` and on a copy of the tag
  v2.11.0 with the same probe tests added. `call/slot.rs`, which decides the hold, is the same
  in both.

  | The peer | reads | and then |
  |---|---|---|
  | has answered, this code | `Goodbye(SessionStopped)`, then the stream ends | holds the call in `AwaitingRedrive`, without audio and with `Busy` for other callers, until ten seconds after its user accepted, and ends it with "The session was stopped". Idle 10,002 ms after the goodbye |
  | has answered, v2.11.0 | the same | the same, idle after 10,004 ms |
  | has answered, both | `Goodbye(None)`, then the stream ends | ends the call as a hang-up, idle after 11 ms |
  | waits for its answer, both | `Goodbye(SessionStopped)`, then the stream ends | waits half a second for another session and ends with "… did not accept the call because the session was stopped", after 518 and 515 ms |
  | rings, both | nothing, the connection closes | closes its prompt within a millisecond |

  The app holds an answer for five seconds at most, so a peer that is blocked there waits five to
  ten seconds. With two apps of this code the blocked callee stayed in `AwaitingRedrive` for
  9,975 ms.
- **Reproduction.** Six tests in `call/offer_protocol.rs` and one in `blocking.rs`. At
  `50337030` all but the control failed.

  | Test | Failure before the fix |
  |---|---|
  | `ms_calls_24_blocking_a_peer_whose_answer_is_held_hangs_up_on_it` | the peer read `[Goodbye { reason: 0 }]` where the test expects `[Goodbye { reason: 3 }]` |
  | `ms_calls_24_removing_a_contact_whose_answer_is_held_hangs_up_on_it` | the same |
  | `ms_calls_24_blocking_a_caller_whose_answer_is_held_declines_its_offer` | `[Goodbye { reason: 0 }]` where the test expects `Reject` with `Declined` |
  | `ms_calls_24_a_block_that_crosses_the_peers_answer_ends_the_peers_call`, which blocks 24 contacts of one app between 0 and 920 µs after their answers | "rounds in which the peer did not hear the end of its call: [(4, [Goodbye { reason: 0 }]), (7, …), (9, …)]". It failed in 20 of 20 runs, with rounds 3 to 10 the most frequent |
  | `blocking::ms_calls_24_blocking_a_callee_whose_answer_is_held_ends_its_call_at_once`, with two apps | "bob waits for a call that cannot come again", the slot at `AwaitingRedrive` |
  | `ms_calls_24_a_goodbye_that_crosses_the_hang_up_on_a_held_answer_leaves_the_next_call` | the second bug below |
  | `ms_calls_24_an_offer_on_a_session_the_callees_dial_replaced_is_not_withdrawn` | none, it is the control for a call that goes on |

- **The other moments of a call.** What a scripted peer read after a block, 40 runs for each
  moment before the fix and 40 after it, and 300 each for the block that crosses the answer.

  | The block comes while | Before | After |
  |---|---|---|
  | the peer's offer rings | `Reject(Declined)`, 40 | the same |
  | the user's offer is not answered | `Withdraw` 39, nothing 1 | `Withdraw`, 40 |
  | the offer wait holds a goodbye (MS-CALLS-22) | `Withdraw`, 40 | the same |
  | the call is active | `Goodbye(None)`, 40 | the same |
  | the app holds the peer's answer for its dial | `Goodbye(SessionStopped)`, 40 | `Goodbye(None)`, 40 |
  | the app holds its own answer for its dial | `Goodbye(SessionStopped)`, 40 | `Reject(Declined)`, 40 |
  | the peer's answer is 0 to 0.6 ms old | `Goodbye(SessionStopped)` 133, `Withdraw` 93, `Goodbye(None)` 73, nothing 1 | `Goodbye(None)` 192, `Withdraw` 108 |
  | the prompt is parked for the replacement of a session | nothing, 40 | the same |
  | the accepted call is held for the caller's next session | nothing, 40 | the same |
  | the peer is in a room leg | `Goodbye(None)`, 1 | the same, 40 |

  In every run the stream ended after the message and the connection closed within 31 ms. In
  the two rows with nothing, no session of the peer carries the call, and the peer learns of the
  end from its closed connection.
- **Fix.** `SessionIo::leaves_call_to_another_session` in `session/idle.rs` is true when the
  session has stopped or was replaced and the call still holds the slot. The three places ask it,
  and only then write `SessionStopped` or `SessionReplaced`. A call that is over takes the path
  of a hang-up, which `call_handshake` already had. The caller says `Goodbye(None)` and the
  callee answers `Reject(Declined)`. The helper looks at the session first. A block and a
  removed contact end the call before they stop the session, so a negotiation that sees the stop
  also sees the end of the call. `offer_call` leaves its wait through the new `leave_offer`
  after a stop and after a hang-up, and withdraws an offer whose call is over in both cases.
- **A second bug in the same lines.** The caller's held answer had a hang-up branch of its own.
  It said goodbye without `expect_crossing_goodbye`, so the goodbye of a peer that hung up in the
  same moment ended the user's next call with "… did not accept the call", as in MS-CALLS-13.
  The branch is gone. The held answer goes on to `call_handshake`, which sets the mark.
  `ms_calls_24_a_goodbye_that_crosses_the_hang_up_on_a_held_answer_leaves_the_next_call` failed
  before with "the goodbye for the call the user left ended the next one".
- **What the block waits for.** Nothing new, `block_peer` is unchanged. It returned after 0.1
  to 3.1 ms in the 1,360 probe runs, and after 0.3 to 0.5 ms on average, before and after the
  fix. Connections, dials and starts find the peer blocked from its first line on. The session's
  writer task sends the goodbye. A scripted peer that answered and then read nothing, with room
  for four more bytes, lost its connection 1.00 s after the block in 40 of 40 runs, which is
  `FINISH_TIMEOUT`.
- **Shutdown and restart.** The drain of a manager iteration stops the sessions and ends the
  user's unanswered call in one directory turn, so the same code decides what the peer reads. In
  100 shutdowns before the fix a peer whose answer was held read `Goodbye(SessionStopped)` every
  time, and a peer that still rang read nothing 59 times and `Withdraw` 41 times. After the fix
  they read `Goodbye(None)` and `Withdraw`, 100 of 100 each.
  A negotiation that was polled between the stop of its session and the end of the call could
  still say `SessionStopped`. That did not occur in these runs. `DirectoryState::drain` now ends
  the calls before it stops the sessions, as it does for a removed contact.
- **Mutants.** Sixteen by hand, against the offer, blocking and contact removal tests, and the
  four that passed those against the whole core integration suite. Fourteen are caught. The
  helper without the look at the call, with that look inverted, true for every live call, and
  never true. `leave_offer` without the `Withdraw`, without the mark that it was sent,
  without the goodbye of a replaced session, and with the look at the call inverted. Each of the
  three places with its old condition, and both held answers with none. The one for the user's
  own answer is caught by `accepted_prompt_on_stale_session_aborts_before_hello_ack` in
  `call/lifecycle.rs` alone. `leave_offer` that withdraws a call that goes on passed every test
  at first, and `ms_calls_24_an_offer_on_a_session_the_callees_dial_replaced_is_not_withdrawn`
  catches it now. Two are left.
  - A stopped session that leaves its offer only when the app's dial replaced it, which is the
    old stop branch. A block reaches that branch only when the stop wins the `select!` over the
    hang-up, once in 40 and once in 300 runs before the fix. The shutdown probe above reaches it
    in about half of its runs and shows the difference, 59 of 100 before and none after. It is
    no test, because it depends on which of the two the `select!` sees first.
  - The helper with `&&` for the `||` between the stop and the lost place in the directory. It
    differs only for a session that was replaced and not torn down yet, see
    [Not covered](#not-covered).
- **What stays.**
  - The two looks of the helper have to keep their order, and no test can hold a block between
    them.
  - By reading only. A dial of the app's own replaces the session that carries the offer, that
    session says `SessionReplaced`, and the user blocks the contact before the new session has
    taken its first step. The block removes the new session, and `stop_peer` forgets the peer's
    withdrawals before that session can send one. The callee's parked prompt would then ring
    until its own deadline, ten seconds at most. The review tried it in 120 live rounds without a
    hit.
- **Review.** Kimi ran its reproduction again, took the fix out to see the six tests fail, and
  found one case that was left. When the user hung up or blocked the contact after the
  replacement and before the old session had told the callee, `leave_offer` still said
  `SessionReplaced` for a call that nobody would offer again. `e9eb4fb7` looks at the call first
  and withdraws the offer. `a_replaced_session_withdraws_its_offer_once_the_call_is_over` in
  `session/negotiation/outgoing.rs` failed before. The order of the drain changed in
  `c80b51af`. The review found no difference between the two orders in 280 transitions.

### MS-ROOMS-19

**`a_start_is_refused_while_the_contacts_only_session_finishes` took a log line for the end of a
session.** Flaky test, low. Found by the rooms area, fixed here in `d1e17dbd`.

- **Where.** The test is in `session/stalled_peer.rs`. What it checks is the `is_finished` branch
  of `DirectoryState::start_call`.
- **Mechanism.** The test sent an offer the client refuses and waited for the line
  `invalid_audio_header_rejected`. The session writes that line, queues the refusal, leaves its
  loop and only then marks itself finished. A start in between is accepted and ended with a notice
  when the session retires. The rooms area saw one failure in a run of the whole suite, and three
  of three with a pause of 5 ms before `mark_finished`.
- **Why the wire gives no signal.** The session queues its last frame before it marks itself
  finished, and a separate task writes it. A first attempt waited for the first four bytes of the
  refusal. With the same pause it failed like the old test.
- **Fix.** The session logs `session_flushing` after it has marked itself finished, and the test
  waits for that line. This is one `info!` line in `session/idle.rs`, the only production change
  of the commit. With it the test passes with the 5 ms pause, passed 20 of 20 runs, and fails with
  "no session can place this call" when `start_call` does not look at `is_finished`.
- **What stays.** The session retires one second after it is finished (`FINISH_TIMEOUT`). A test
  thread that stalls for that second between the log line and its start fails the test's
  precondition, with a message that says so.

### MS-CALLS-25

**A peer that was killed and started again cannot call a contact until the contact's transport has
given up the old session.** Bug, medium. Fixed in `6dbb8b32` and, after a review, `b5986591`. Seen
once on an Android 16 emulator on 2026-12-29, with a CLI as the contact, and reproduced on Linux in
the core integration suite.

- **What was seen on the emulator.** The app was ended with `am force-stop` and started again about
  four seconds later, at 12:34:20. The contact still held the session of the old process. It logged
  `session_collision_deferred_candidate` for the new connection at 12:34:21 and
  `session_candidate_message_buffered` for the app's call offer at 12:34:26. The contact showed no
  prompt. The app withdrew the offer at 12:34:38 and told its user "Alice did not respond to the
  call". The contact's old session ended with `TransportRecv` at 12:34:49, about half a minute after
  the process had gone, and the new connection took its place.
- **Mechanism.** A connection that arrives while a session of the same peer exists waits until that
  session ends, and may buffer one message. A process that is killed closes nothing, so the old
  session lasts until its connection times out. A call offer waits for ten seconds.
- **Reproduction on Linux.** `a_peer_that_was_killed_and_started_again_can_call_a_contact_that_sorts_first`
  in `session/restarted_peer.rs`, with two real clients. The peer's first run is on a runtime of its
  own with one worker thread, which the test blocks for good. Nothing is closed and nothing is
  answered after that, as after `SIGKILL`. A second client with the same key then dials and calls.
  At `60a8a81f` the contact parked the new connection 1.2 s after the kill and buffered the offer a
  second later. It showed no prompt, the caller withdrew the offer after its 12 s, and the contact
  left the old session 34.1 s after the kill. A call that ran when the peer was killed ended on the
  contact 30.0 s after the kill.
- **Two CLI processes were not used.** The CLI finds its peers through a relay and a DNS server,
  which here is the Docker stack of the system tests. Those were left to the lead.
- **Key order and direction.** The peer that was started again dials, because it has no session.
  The contact does not, because it believes it has one. Of two connections the side with the lower
  key keeps the one it dialed (`should_keep_new_session`). So at a contact with the lower key the
  peer's new connection loses and waits, which is the bug. At a contact with the higher key the new
  connection wins and replaces the dead session when it arrives, 1.2 s after the kill in
  `a_peer_that_was_killed_and_started_again_can_call_a_contact_that_sorts_last`, which passed before
  the fix as well.
- **Why a connection waits.** Two dials that cross make two live connections, and both sides have to
  keep the same one. The other stays parked for as long as the session lasts and takes over when the
  session ends. A session can carry a call, a prompt or a room leg, which a replacement would end.
  The registry of parked connections relies on one more fact, stated in `directory/candidates.rs`:
  a peer dials only while it has no session. The fix uses it. A newer connection behind a
  connection that stays silent comes from a peer that has lost the older one.
- **Fix.** A connection that has to wait challenges the session ahead of it
  (`SessionState::challenge_for_newer_connection`) and leaves it a weak handle to itself. The
  session's connection monitor, which samples once a second, then watches the count of received
  datagrams of both connections (`PeerSilence` in `session/peer_silence.rs`):
  - The monitor closes the session's connection when three things hold. The peer has sent nothing
    on it for eight seconds, counted from the last datagram and so including the time before the
    challenge. The peer was heard on the newer connection later than 5.5 s into that silence. The
    newer connection still waits. The transport pings after five seconds of silence, so a peer
    that is heard elsewhere after that has had the ping and has not answered it. The session ends
    as on a connection that timed out, and the parked connection is promoted with the offer it
    buffered.
  - A peer that is silent on both connections is away, as when its device sleeps or its network
    is down, and its session waits. When the newer connection was silent for eight seconds itself
    and is heard again, the silence of the session's connection counts from that moment, so the
    peer has eight seconds to answer there as well.
  - A datagram after the challenge answers it for good. After two dials that crossed, the session
    is heard within seconds, and a later gap in the network does not move it.
  - Nothing new goes over the wire. The close has code 0, like every other close of a session.
- **Review of `6dbb8b32`.** That commit closed the connection after eight seconds of silence
  whenever a newer connection still waited, and did not look at the newer one. A reviewer held up
  a scripted peer for ten seconds with a second connection of the same peer parked. The session
  was replaced, and with a call the user read "The call ended unexpectedly", although the peer
  answered again after the ten seconds. `b5986591` adds the newer connection's count to the rule.
  Two tests have both connections of the peer on runtimes that the test holds up for 9 to 12 s:
  `a_session_whose_peer_is_away_from_both_connections_waits_for_it`, where the peer comes back on
  the newer connection three seconds before the older one, and
  `a_call_with_a_peer_that_is_away_from_both_connections_goes_on`. At `4ea8a6fe` the first failed
  with another session id and the second with `[("The call ended unexpectedly", false)]`. The
  reviewer also saw that two tests failed without the fix by a missing log line alone. No test
  waits for that line now. `a_session_heard_beside_a_newer_connection_survives_a_later_silence`
  holds the session's path for 12 s while the peer is heard on the parked connection, and fails by
  the session id when an answer is not kept.
- **Why the test is passive.** iroh 1.6 gives a connection no ping (`noq::Path::ping` is not
  reachable through `iroh::endpoint::Connection`), and a `KeepAlive` on the control stream is out of
  protocol during a prompt. The transport of each side pings after five seconds without a datagram,
  so a peer that is there is heard at least that often. Measured with the monitor at 100 ms for
  50 s each: the longest gap was 5.0 s with a scripted peer on a direct path, between two apps on a
  direct path, and with a scripted peer through the test relay. Eight seconds leave three for the
  answer to arrive. The 5.5 s are between five and six samples. Two counts that changed six
  samples apart changed more than five seconds apart.
- **Measured with the fix.** In three runs of the first test the contact closed the old connection
  7.7, 8.7 and 7.7 s after the new connection had arrived, which was 9 to 10 s after the kill, and
  showed the prompt in the same instant. The eight seconds grow by up to two, because the monitor
  sees a datagram up to a second late and looks once a second. With the emulator's times the old
  session would have gone by 12:34:26, when the offer arrived.
- **Measured at `b5986591`.** The test now starts the second run two seconds after the kill. In ten
  runs the contact closed the old connection 6.7 to 6.8 s after the new connection had arrived,
  about ten seconds after the kill. In `a_call_with_a_peer_that_was_killed_ends_when_the_peer_is_back`
  the second run connects about 0.3 s after the last audio packet of the first. Its first ping is
  answered less than 5.5 s into the silence and proves nothing, and the contact closed the old
  connection at its second ping, 10.6 to 10.7 s after the new connection had arrived, in 30 of 30
  runs. `6dbb8b32` took 7.7 to 8.7 s there.
- **A call on the dead session.** `a_call_with_a_peer_that_was_killed_ends_when_the_peer_is_back`
  kills the peer during a call. The contact's call ends with "The call ended unexpectedly", the
  same end as at the transport's timeout with the fix switched off, and the next call of the peer
  connects.
- **A session that is only slow.** Three tests hold up the runtime of a scripted peer, so that its
  transport answers nothing for a while, with a second connection of the same peer parked:
  `a_session_whose_peer_answers_late_keeps_its_place_before_a_newer_connection` (5 s of silence,
  then heard), `a_session_heard_beside_a_newer_connection_survives_a_later_silence` (heard, then
  12 s of silence) and `a_silent_session_keeps_its_place_once_the_newer_connection_is_gone` (10 s of
  silence after the second connection has closed). Each then sends an offer on the old session and
  waits for its prompt. Thirteen unit tests of `PeerSilence` pin the limit, the 5.5 s and the
  return of the newer connection to the millisecond.
- **A peer on v2.11.0, and a slow path.** The change is on the side that holds the old session and
  sends nothing new, so it works for a peer of any version that was started again. A contact on
  v2.11.0 keeps the half minute. v2.11.0 uses iroh 1.6.0 too, with the same five seconds. On a slow
  path a peer that is there is heard after five seconds and one round trip. A session is closed
  wrongly only if two dials cross, the kept connection then hears nothing for the limit in its
  first seconds, and the peer is heard on the parked connection later than 5.5 s into that
  silence. That takes a path that loses the kept connection's ping and its repeats for three
  seconds and carries the parked connection in the same seconds. Both sides hold the parked
  connection in that case, and the session moves to it.
- **Mutants.** Twelve by hand at `6dbb8b32`, all caught. Twenty-six by hand at `b5986591`, 25 caught:
  the challenge not sent, not taken up or not acted on, the newer connection's count not read or
  frozen, a newer connection that counts as heard every second, a rule that does not ask for the
  newer connection, no new time to answer after the peer was away, new time at every datagram
  and an exclusive bound for it, 0 s, 4.5 s, 6.5 s and an exclusive bound in place of the 5.5 s,
  a limit of 4 s and of 12 s, an exclusive limit and no limit, an arrival that does not count as
  heard, a newer datagram whose time is not kept, a challenge that is never answered, an answer
  that is reported again every second, silence counted from the challenge, a last datagram whose
  time is not kept, a connection that is not closed, and a stop of the session in place of the
  close, which the call test catches by the end message. Most of the bounds fail the unit tests
  alone, because the integration tests cannot place a silence to the second.
  - **Not caught: a close without a waiting connection.** At `6dbb8b32`
    `a_silent_session_keeps_its_place_once_the_newer_connection_is_gone` caught it. Its second
    connection now leaves before it can show that the peer ignored a ping, so the session stays
    without the check. The check decides only when a connection that was heard later than 5.5 s
    into the silence leaves before the eighth second. A test of that would hang on the timing
    within those 2.5 s and was not written.
- **What stays.**
  - The contact can be reached eight to ten seconds after it last heard the peer, when the
    peer's next run connects more than a second after that. A call placed at once rings that
    long before it is shown.
  - A next run that connects within a second of the last datagram is told from a peer that is
    away at its second ping, 10.6 s after it connected. An offer sent in its first second waits
    longer than its ten seconds and is not shown. This follows from the rule and the measured
    time of the call test, and was not run with an offer. No app starts that fast. A test does,
    so the two tests with an offer wait two seconds before the second run.
  - A session can still end wrongly when the network loses the ping of its connection and the
    repeats of that ping for three seconds or longer, and the peer is heard on the newer
    connection later than 5.5 s into the silence. A gap of the newer connection under eight
    seconds is not taken for the peer being away, because its pings are five seconds apart.
  - While the contact still shows a call with the process that is gone, the parked connection
    answers an offer of the peer's next run with `Busy` at once, as before. That window is now ten
    to eleven seconds, where it was thirty. This is from reading the code and was not run.
  - The emulator run was not repeated with the fix, and no phone was used. The relay in the tests
    is in the same process, so a path with real latency or loss was not measured. A device that
    sleeps was played by a runtime that the test holds up.

### MS-CALLS-26

**Closing a browser tab during a call leaves the other side in it for half a minute.** Bug, medium.
Fixed in `411bbca5`. Reported by the owner on the preview of this branch, and the same in v2.11.0.

- **Mechanism.** Nothing ran when the page went away. The other side waited for the connection to time
  out, 30.5 s in two browser profiles, and then showed "The call ended unexpectedly".
- **Why a hang-up at `pagehide` is not enough.** In a wasm build with threads, tasks wake each other with
  `Atomics.waitAsync`, whose promise the browser resolves in a later turn of its event loop. A page that
  closes gets no such turn. Of four closed tabs none sent the goodbye. Starting at `beforeunload` sent
  it in one of four.
- **Fix.** `startup.js` keeps the waits, and at `pagehide` it wakes the tasks in microtasks, which the
  browser still runs. It stops after 100 ms. The CLI heard an ordinary hang-up 7 to 19 ms after the tab
  closed, in ten of ten tries. A prompt that still rings closes, and a room is left.
- **Tests.** `test_closing_the_tab_hangs_up`, `..._withdraws_a_call_that_still_rings` and
  `..._leaves_a_room`, and `test_tasks_of_the_core_finish_before_the_page_goes` for the page alone.
- **What stays.** The contact is shown online until the connection times out, because closing it takes an
  answer from the other side. In WebKit only going to another page was tested. Playwright closes its tabs
  there without a `pagehide`.

## The read-only review's candidates

A reviewer read the same files without running anything and ranked what it suspected. The verdicts
for the candidates in this area:

| Candidate | Verdict |
|---|---|
| 1. The controller ends the call on a stale `HelloAck` and tells the peer nothing | No bug. The peer that sends this `HelloAck` gave way to an offer the user had withdrawn, and the `Withdraw` precedes everything else the user sends. The peer's void-offer goodbye is what `expect_crossing_goodbye` waits for. The test was weak, see MS-CALLS-07 |
| 2. An accepted offer's setup is bounded by the prompt's deadline | Intended, from `12ae4723` "bound the setup of an accepted call": the browser waits for the microphone permission during setup, and the caller gives up two seconds after the deadline. `docs/CONCEPTS.md` said the deadline does not cover an accepted offer, and now says what the code does. Tests in MS-CALLS-08 |
| 3. A second `Hello` during an open prompt drops the new offer | Confirmed, MS-CALLS-03. The prompt closes with `IncomingCallClosed` and no `CallEnded` |
| 5. The `MAX_WAITING_BYTES` boundary is not pinned | Confirmed as a weak test, MS-CALLS-06 |
| 8. An `Err` from `run_direct_call` never holds an accepted call | No bug. `start_call_audio` and `CallAudio::stop` return device and join errors. `TransportSend` and `TransportRecv` come only from the control stream and the video transport, and the controller turns those into `CallEnding::failed`, which holds |
| Weak 7. The "moved on" branch of `claim_incoming` followed by a pause | Test added, MS-CALLS-11 |
| Weak 8. A session-critical error during the setup of an accepted call | Not reachable: the setup returns device errors only |
| Weak 9. `DirectoryState::settle` for a session without a successor | In `directory/`, left to that area |
| Weak 10. `ControlWriter::finish` when the peer never stops the stream | Test added, MS-CALLS-12 |
| Weak 11. `PendingAnswer` dropped after the user accepted | Covered by `an_acceptance_is_never_lost_between_a_prompt_and_its_negotiation`, and `leave(false)` by the new `an_acceptance_left_unread_on_a_live_session_ends_its_call` |
| Weak 13. The two-second wait for a superseded call | Test added, MS-CALLS-08 |

## Stress and fuzz runs

All with `--retries 0`, on a machine that five other agents loaded at the same time.

| Run | Result |
|---|---|
| `ms_calls_stress_messages_in_any_order_leave_the_session_usable` (`75f9ed7c`): a scripted peer sends every message kind in a seeded random order, with offer ids of its own, of the user's calls and of no call, and unreadable frames, while the user calls, accepts and hangs up. Seeds 1 to 6 and 100 to 219 at `2fe435bf`, and 300 to 335 at `867d01df` | every seed left the slot free after a hang-up and the session able to carry a call. Forty seeds in one test ran into nextest's 60 s limit, so a batch has twelve |
| `truncated_and_corrupted_frames_decode_or_fail_without_a_panic` in `messages.rs` (`34b9d8db`): every byte position of every message shape, five values each | no panic, and every result is an error or a message that passes its limits |
| `ms_calls_02` and `ms_calls_05`: a peer that writes frame after frame without a pause during an offer and during a prompt | 5 of 5 failures before each fix, 10 of 10 and 5 of 5 passes after |
| `--stress-count 10` for `call::`, `session::`, `chat::` and `contact_removal::` | 10 of 10 iterations at `f6206bbb` (224 tests each) and at `d1e17dbd` (234). 9 of 10 at `c607f373` and at `867d01df`, each with one failure of the test of MS-CALLS-19. 9 of 10 at `4b5e9f8b` (235), with one failure of the test of MS-CALLS-21. After the fix of that test in `59e9e5c9` the group `call::negotiation_races::` passed 10 of 10, and the whole run was not repeated |
| Main suite at `59e9e5c9` | 507 run, 507 passed, 2 skipped |
| Core integration suite at `59e9e5c9` | 376 run, 376 passed (1 slow), 180 s |
| `cargo fmt --check` and Clippy for `telepathy_core` with `--all-targets --all-features` at `59e9e5c9` | clean |
| The same checks on the merged campaign code after MS-CALLS-22, at `06e1fe0d` | fmt and Clippy clean. Main suite 682 run, 682 passed, 2 skipped. Core integration suite 405 run, 405 passed (2 slow), 188 s |
| `--stress-count 10` for `call::` and `session::` | 10 of 10 iterations at `9cf5578d` (225 tests each) and at `06e1fe0d` (231) |
| The ten `ms_calls_22` tests, `--stress-count 20` at `06e1fe0d` | 20 of 20 iterations |
| The checks again after MS-CALLS-23, at `718e5ce1` | fmt and Clippy clean. Main suite 698 run, 698 passed, 2 skipped. Core integration suite 409 run, 409 passed (2 slow), 191 s |
| The 23 tests that MS-CALLS-23 added or changed, unit and integration, `--stress-count 10` at `718e5ce1` | 10 of 10 iterations |
| Line coverage of the main and the core integration suite at `718e5ce1`, with `cargo llvm-cov nextest` | 698 and 409 tests passed. The counts are in MS-CALLS-23 |
| Probes for MS-CALLS-24 with a scripted peer, at `50337030` and with the fix: a block at ten moments of a call 40 times each, a block 0 to 0.6 ms after the peer's answer 300 times, a shutdown with a held answer and with an unanswered offer 100 times each | every run passed, and the counts of what the peer read are in MS-CALLS-24 |
| The checks after MS-CALLS-24, at `b57a1d1d` | fmt and Clippy clean. Main suite 744 run, 744 passed, 2 skipped. Core integration suite 432 run, 432 passed (2 slow), 196 s |
| `--stress-count 10` for `call::`, `session::` and `blocking::` at `b57a1d1d` | 10 of 10 iterations (250 tests each), 1,282 s |
| The seven `ms_calls_24` tests, `--stress-count 20` at `b57a1d1d` | 20 of 20 iterations. At `50337030` the test of a block that crosses the answer failed in 20 of 20 |
| `system-tests/tests/test_blocking.py` through `run-in-user-namespace.sh` as the normal user, two workers, at `b57a1d1d` | 5 passed in 29 s. The other system tests were not run |
| The checks after MS-CALLS-25, at `6dbb8b32` | fmt and Clippy clean. Main suite 751 run, 751 passed, 2 skipped. Core integration suite 438 run, 438 passed (1 slow), 198 s. `cargo check` for `wasm32-unknown-unknown` exits 0 |
| The six tests of `session/restarted_peer.rs` and the six unit tests of `PeerSilence`, `--stress-count 10` at `6dbb8b32` | 10 of 10 iterations, 124 s |
| `--stress-count 10` for `session::`, `call::` and `room::` at `6dbb8b32` | 10 of 10 iterations (310 tests each), 1,658 s |
| Gaps between datagrams on an idle session, with the monitor at 100 ms, 50 s each: a scripted peer on a direct path, two apps on a direct path, a scripted peer through the test relay | the longest gap was 5.0 s in each |
| The checks after the review of MS-CALLS-25, at `b5986591` | fmt and Clippy clean. Main suite 758 run, 758 passed, 2 skipped. Core integration suite 440 run, 440 passed (2 slow), 208 s. `cargo check` for `wasm32-unknown-unknown` exits 0 |
| The eight tests of `session/restarted_peer.rs` and the thirteen unit tests of `PeerSilence`, `--stress-count 10` at `b5986591` | 10 of 10 iterations, 183 s |
| `--stress-count 10` for `session::` at `b5986591` | 10 of 10 iterations (53 tests each), 427 s |
| The three tests with a peer that was killed, `--stress-count 20` on the code of `b5986591` with the second run started at once | 20 of 20 iterations. The contact closed the old connection 7.7 to 8.8 s after the new one had arrived in the test with an offer, and 10.6 to 10.7 s in the test with a call |

## Handed over

- **`CodecConfig::residual_bits` is not limited by the core.** Confirmed and fixed as
  [MS-AUDIO-17](audio.md#ms-audio-17-codec-bits-that-peers-refuse).
  `CodecConfig::within_limits` in `types.rs` clamps `vbr_effort` alone, and `plan_capture` in
  `media/audio.rs` copies `residual_bits` into the `AudioHeader` of every offer and answer. The
  Flutter settings clamp the value to 2 to 8, but any other frontend can set one outside. Every
  peer then refuses the header, and an idle peer also ends the session
  (`invalid_audio_header_rejected` in `session/idle.rs`). Before MS-CALLS-04 the callee of such a
  user also stayed in its call.

## Not covered

- **The web build.** Sixteen mutants are in code that is compiled for `wasm` alone: the microphone
  that the call slot hands from the offer to the call's audio, and the error kinds for a refused
  microphone, a cancelled future and the web timer. `cargo check` for `wasm32-unknown-unknown`
  passes at `f6206bbb`, and no test runs there.
- **The deadline and the hang-up of a setup that follows a prompt.** On a native build that setup
  blocks its thread, so neither branch of the `select!` in `negotiate_incoming_call` is polled
  before the setup returns. Tests reach both only for an offer that a new session took over, whose
  setup waits for the device the first one holds.
- **A session that was replaced and not torn down yet.** Five surviving mutants differ only
  there. The directory admits the replacement, and the worker that admitted it stops the replaced
  session in its next step. Each of these conditions is checked a few awaits after another check
  of the same, so a test would have to hold the worker between its two steps, and the code has no
  place to do that without a hook: the `||` that `call_handshake` asks for a call that is over, since
  MS-CALLS-24 in `SessionIo::leaves_call_to_another_session`, the guard
  for `SessionStopped` in `perform_call_handshake_dispatch`, the refusal of a crossing offer in
  `step_offering` and the two conditions of `session_outer` for an unreadable frame that arrives
  between the user's start of a call and the session's pick-up of it.
- **An acceptance in the instant a prompt's negotiation leaves.** `PendingAnswer` has unit tests
  for it. The two hand-written mutants that change which way `await_answer` leaves (9012, 9015)
  need the user's answer between the `select!` and the `leave` that follows it.
- **An answer that becomes readable in the same poll as the caller's deadline** is read as a stale
  answer half the time, see MS-CALLS-02.
- **Room legs.** `room_handshake.rs` and the room arms of the negotiation are in this area's files
  and were mutated (five mutants in `room_handshake.rs`, all caught), but their tests are the room group's, which the rooms area
  owns. Only the second pass and the hand-written mutants ran those tests.
- **Statement deletions and macro bodies** are not generated by cargo-mutants. The hand-written
  set covers the branches of four `select!` bodies and the candidate loop, not every statement.
- **The system tests** over Docker Compose were not run for this area.

