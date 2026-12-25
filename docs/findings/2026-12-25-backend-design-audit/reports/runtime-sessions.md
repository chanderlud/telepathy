# Runtime check of the session findings

Tested at `614213e1` in `backend-audit-probes`. Every probe asserts the correct behaviour, so a failure reproduces the finding. No production code changed and no pause was injected into it. The worktree is clean again, and each patch applies to it on its own.

## Results

| Finding | Result | Test | Observed | What a user sees |
|---|---|---|---|---|
| SESS-01, no later Hello | Reproduced, 5 of 5 | `sess_01_a_prompt_accepted_while_parked_ends_when_no_offer_follows` | Prompt accepted, slot goes Idle at the offer deadline, call states `[]` | The call stays on "Connecting" until the user presses End |
| SESS-01, withdrawal | Reproduced, 5 of 5 | `sess_01_a_prompt_accepted_while_parked_ends_when_the_caller_withdraws` | Slot Idle, call states `[]` | Same, although the caller has already hung up |
| SESS-01, hang-up | Reproduced, 5 of 5 | `sess_01_a_hang_up_after_accepting_a_parked_prompt_frees_the_slot` | `end_call` took 5.00 s, slot still `PendingIncoming`, next call `CallAlreadyActive` | End takes five seconds, and new calls are refused until the offer expires |
| SESS-03, direct call and room offer | Reproduced, 5 of 5 | `sess_03_a_direct_call_does_not_accept_a_crossing_room_offer` | The room offer gets `HelloAck`, slot `ActiveDirect` | A direct call connects to someone who was joining a room |
| SESS-03, room and direct offer | Reproduced, 5 of 5 scripted and 13 of 60 rounds with two real apps | `sess_03_a_room_does_not_accept_a_crossing_direct_call`, `sess_03_real_apps_agree_on_the_kind_of_a_crossed_call` | A: `RoomCall` with `RoomJoin(B)`. B: `ActiveDirect`, `Connected` | One user is in a room and the other in a direct call, each shown as connected to the other |
| SESS-03, two rooms | Reproduced, 5 of 5 scripted and 1 of 60 rounds with two real apps | `sess_03_a_room_does_not_admit_a_member_offering_another_room`, `sess_03_real_apps_in_different_rooms_do_not_join_each_other` | `RoomJoin` on both sides although the room hashes differ | Members of two different rooms appear in each other's room |
| SESS-03, Withdraw while dialing | Reproduced, 5 of 5 for each of two orders | `sess_03_a_withdrawn_crossing_offer_leaves_the_users_own_call_ringing`, `sess_03_a_late_withdrawal_leaves_the_call_back_ringing` | `CallEnded("Received an unexpected message from ...", true)` | The user's own call ends with that message |
| SESS-04 | Reproduced with a scripted peer, 5 of 5. No path found in the app's own sender | `sess_04_a_hang_up_buffered_behind_a_redriven_offer_ends_the_call`, `sess_04_a_replacement_goodbye_buffered_behind_an_offer_holds_the_call` | Still `ActiveDirect` 15 s after the caller's Goodbye | Nothing expected between current app versions |
| SESS-09 | Reproduced with real apps, 47 of 400 joins | `sess_09_real_apps_join_an_unsaved_member_on_the_first_dial` and four more below | A redial was needed, and meeting took 0.33 to 2.8 s against a median near 13 ms | An unsaved room member sometimes appears up to a few seconds late |
| SESS-06, ordinary restart | Reproduced, 3 of 3 runs, 37 late statuses in 60 restarts | `sess_06_no_status_follows_stopped_on_an_ordinary_restart` | `Connected` 12 µs to 15 ms after `Stopped` | At most a brief flicker, because the next `Starting` clears the list |
| SESS-06, session taken over | Reproduced with a scripted peer, 3 of 3 | `sess_06_a_contact_without_a_session_stays_offline`, `sess_06_no_status_follows_stopped_after_a_takeover` | `Connected` every second after `Inactive` with no session, and about 0.78 s after `Stopped` | An offline contact shows as online, and calling it fails |
| SESS-02 | Reproduced in a directory unit test, one run of 40,000 attempts. Not shown through a whole app | `sess_02_a_held_call_never_resumes_without_its_acceptance` | 16,948 resumed without the acceptance, 980 carried it, 22,072 had expired | From the code, the call stays on screen after the backend has declined and released it |

Nothing was refuted outright, and nothing needed the "injected only" label.

## Reachability

**SESS-01.** The accept has to land between the old session ending and the offer arriving on the new one, and then the caller has to withdraw, disappear or be hung up on. `sess_01_control_a_redrive_answers_a_prompt_accepted_while_parked` passes, so an accept in that gap works when the caller does re-drive the offer. On the Flutter side, `acceptCall` in `lib/main.dart` sets Connecting before it returns true, and only a call state or the End button clears it.

**SESS-03.** The scripted cases need the app to have the lower key. The real-app probes start both users 0 to 5.9 ms apart on loopback. A real network has a longer crossing window, which I did not measure. An idle session does decline the same room offer (`sess_03_control_an_idle_session_declines_another_rooms_offer`). In the first Withdraw order both users call at once and the peer cancels. In the second the user declines and calls straight back. A real peer sends `Withdraw` in both.

**SESS-04.** The claim about the receiver holds: the controller never reads the queued frame. In `negotiation/outgoing.rs`, a caller that hangs up on an unanswered offer sends `Withdraw`, and `sess_04_control_a_buffered_withdrawal_is_not_skipped` passes. The only Goodbye I found that the app can write behind an unanswered Hello is `SessionReplaced`. That caller already has a new connection, which should replace the affected session. This last step comes from reading the code. I also did not test a buffered room offer.

**SESS-09.** The report rated the frequency as medium confidence. The race exists on both sides:

* **Dialer.** The keepalive went out before the offer in 21 of 1,290 room dials on an idle machine and 30 of 1,456 with 60 busy threads (`sess_09_a_room_dial_offers_the_room_first_when_idle`, `..._under_load`). Only dials that landed while the room was live count.
* **Listener.** Its own first tick can end the session before it reads an offer that has already arrived. `sess_09_an_unsaved_members_first_offer_is_accepted` failed 6 of 40 and 3 of 10 times.
* **Keepalive received first.** This ended the session in 10 of 10 runs (`sess_09_a_keepalive_before_the_offer_keeps_an_unsaved_members_session`).

In one debug run of the real-app probe, the single redial matched a single `session_keep_alive_sent`. Every join did succeed in the end.

**SESS-06.** The restart probe times each restart to the moment 24 monitors report, so its rate is far above normal use. The takeover needs a contact that connects, opens no stream for 12 s and connects again. The real dialer opens its stream straight after connecting, so this should be rare. The abandoned connection had no close reason after its session ended, and its monitor kept reporting. I did not test the report's claim about a live room predecessor.

**SESS-02.** The re-drive has to reach the directory in a window of roughly 2 µs (debug build) at the end of the ten-second acceptance. The probe picks the call time and pauses nothing. The user-visible effect comes from the code: `acceptCall` returns false while a call is shown, so `incoming.rs` declines the offer, releases the slot and drops the result of `release_pending`, and no `CallEnded` is sent.

## Corrections made along the way

* The first SESS-09 dial counts sampled nothing, because the scripted members' addresses were missing. The probe now requires more than 100 offers.
* The next counts, 39 of 1,449 and 41 of 1,328, could include dials that landed as a room ended. The figures above exclude those.
* A SESS-09 test written as a control failed intermittently. It turned out to be the listener side of the same race, and it is now named as a reproduction. `sess-09-listener-control.log` has the old name.

## Commands

Run from the worktree root after `git apply repro/<name>.patch`. Paths are under `/home/coder/.quarantine/backend-design-audit/phase3/`.

| Patch | Command | Log |
|---|---|---|
| `sess-01-accept-while-parked` | `cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --no-fail-fast sess_01` (the five runs are nextest's retries) | same name |
| `sess-02-held-call-expiry` | `cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --lib --features native --retries 0 --success-output immediate --stress-count 3 sess_02` (stops after the first failing run) | same name |
| `sess-03-crossed-offers` | `repro/run-probe.sh sess-03-crossed-offers sess_03 --stress-count 5` before the real-app tests were added, then `repro/run-probe.sh sess-03-real-apps sess_03_real` | `sess-03-crossed-offers`, `sess-03-real-apps` |
| `sess-04-buffered-goodbye` | `repro/run-probe.sh sess-04-buffered-goodbye sess_04 --stress-count 5` | same name |
| `sess-06-late-status` | `repro/run-probe.sh sess-06-late-status sess_06 --stress-count 3 --success-output immediate` | same name |
| `sess-09-keepalive-first` | `repro/run-probe.sh sess-09-keepalive-first sess_09_a_keepalive sess_09_an_unsaved sess_09_real --stress-count 10 --success-output immediate -j 1` and `repro/run-probe.sh sess-09-room-dials sess_09_a_room_dial -j 1 --success-output immediate` | `sess-09-keepalive-first`, `sess-09-room-dials`, `sess-09-listener-control`, `sess-09-attribution` |

`run-probe.sh` turns nextest retries off and overwrites the log it is given. I ran only these probes, not the full test suites.

## Relevant output

~~~text
SESS-01  the user accepted the call and must hear one end; slot Idle, prompts accepted 1, prompts cancelled 0, call states []
SESS-01  hang-up: end_call 5.001150317s, slot PendingIncoming, next call Err(Error { kind: CallAlreadyActive })
SESS-02  980 carried, 22072 expired, 16948 resumed without the acceptance; first (slot, already accepted, a new prompt may open): Some((PendingIncoming, true, true))
SESS-03  direct x room: answer Some(HelloAck { .. }), slot ActiveDirect, states [Connected]
SESS-03  real room x direct: 13 of 60 rounds mixed
SESS-03  real room x other room: 1 of 60 rounds mixed
SESS-03  withdraw while dialing: slot Idle, states [CallEnded("Received an unexpected message from Søren Kierkegård", true)]
SESS-04  buffered goodbye: 15.039590845s after the answer: slot ActiveDirect, states [Connected]
SESS-06  Connected after Inactive: [992.193129ms, 1.992151557s, 2.99240091s], has a session: false
SESS-06  Connected after Stopped: [786.861975ms]
SESS-06  ordinary restart: 17, 12 and 8 late statuses, each in 20 restarts of 24 sessions
SESS-09  real unsaved members: 36 of 40 joins on the first dial, median 13.424067ms; redialed: (2, 1.025881077s), (2, 973.49378ms), (2, 1.006967616s), (2, 948.200128ms)
~~~
