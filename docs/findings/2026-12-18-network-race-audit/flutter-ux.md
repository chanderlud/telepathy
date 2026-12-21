---
title: Network race audit — flutter-ux findings
date: 2026-12-18
module: telepathy (Flutter)
tags: [race-hunt, flutter, ux, manager-lifecycle, call-controls, errors]
problem_type: race-condition
---

# Network race audit: flutter-ux

Scope: `lib/**/*.dart` except the generated bridge — controllers, screens,
widgets, `main.dart`/`app.dart`, the mock backend — read against the actor
plan's boundary rules (`docs/plans/2026-12-12-001-refactor-telepathy-core-actors-plan.md`)
and the callback wiring in `lib/main.dart`. Reproductions live in
`test/widgets/contacts/session_errors_test.dart` (ux-1, ux-3) and
`test/widgets/call/mute_deafen_sounds_test.dart` (ux-4); all of them FAIL on the audited code
(`master` @ cbbe3e6e) and pass with the candidate fixes described below,
which were applied locally and reverted (the commit contains no production
change).

Only bugs reachable through importable production code are confirmed. The
`FlutterCallbacks` closures in `main.dart` (`acceptCall`, `callState`) are
local functions and cannot be driven from a test; candidates that live only
there are listed under "Suspected" with what blocked them.

## Summary

| ID | Status | Location | Mechanism | Test | Attempts failed |
|---|---|---|---|---|---|
| ux-1 | **Confirmed** | `contact_widget.dart:261`, `add_entry_dialog.dart:266`, `contacts_list.dart:145` | `startSession` / `restartManager` futures are discarded without a listener, so the backend's `RuntimeNotReady`, `RuntimeSetupFailed` or `ManagerRestartDuringCall` becomes an unhandled zone error and the row, dialog and header stay exactly as they were | three tests, one per surface | 7/7 per test over 5 runs of the file, one with all cores busy |
| ux-2 | **Confirmed** | `contact_widget.dart` `_showEditDialog` delete path (`_isCallTarget`, 48–50, checked at 91 and 100) | the delete lock only covers the call's own contact, but `stopSession` replaces the desired runtime (`remove_desired_contact_infallible` → `advance`), which drains every session of the live iteration; deleting any contact ends a call with someone else | `ux-2: deleting a contact while on a call with someone else is refused` | 7/7 |
| ux-3 | **Confirmed** | `state_controller.dart` `setSessionManager` (295–298), `sessions` map (40) | the manager's drain tears every session down without emitting `Inactive` (a drained session is no longer "current"), and the frontend keeps the last `Connected` status across `Stopped`/`Starting`/`Failed`, so contacts stay online with call buttons that cannot work | `ux-3: a manager restart retires the session statuses the rows show` | 7/7 |
| ux-4 | **Confirmed** | `call_controls.dart` mute (365–384) and deafen (394–416) `onPressed` | the frontend state and `setMuted`/`setDeafened` are applied only after two awaits (`readSeaBytes`, `playSoundEffect`); while the sound asset loads the mic/speaker stays open with an unchanged control, so a second press cancels the first and the user hears the wrong sound | `ux-4: mute …` and `ux-4: deafen …` | 7/7 per test |

## ux-1: start and restart errors are swallowed at the API surface

**Status: Confirmed.**

### Where

- `lib/widgets/contacts/contact_widget.dart:261` — the "Retry the session
  initiation" button: `onPressed: () { telepathy.startSession(contact: widget.contact); }`.
- `lib/widgets/contacts/add_entry_dialog.dart:266` — `_submit`:
  `telepathy.startSession(contact: contact);` inside a `try/on DartError`
  that can only ever see the synchronous `addContact` failure, then
  `Navigator.pop(context)`.
- `lib/widgets/contacts/contacts_list.dart:145` — the failed-manager restart
  button: `onPressed: () { telepathy.restartManager(); }`.

`startSession` (`flutter.rs:89`, `Result<(), DartError>`) fails with
`RuntimeNotReady` when the manager is not started, was shut down, has not
applied its runtime within 30 s, or its dial queue closed; with
`RuntimeSetupFailed` when the iteration's setup failed; with
`RuntimeSuperseded` when a contact removal or identity switch replaced the
revision while the request waited (`runtime/manager/mod.rs:109–166`,
`runtime/intent.rs:171–204`). `restartManager` (`flutter.rs:134`) fails with
`ManagerRestartDuringCall` whenever the call slot is not idle, or with
`RuntimeSetupFailed`/`RuntimeManagerStopped` from the readiness wait
(`runtime/manager/mod.rs:98–109`).

### Trigger

1. The manager is `Failed` (retry budget exhausted after an endpoint error) or
   still `Starting`; the user presses Retry on an `inactive` contact, or
   presses the header's restart button, or adds a contact.
2. The bridge future completes with `DartError` on the next microtask. There
   is no listener and no `await`, so the error goes to the zone's unhandled
   error handler (printed by the root zone in release builds).
3. Nothing in the tree changes: the row keeps its retry button, the header
   keeps the failed icon, the add dialog closes with the new contact in
   `unknown` status (which offers neither retry nor explanation).

### Symptom

The button appears dead. Retry can be pressed indefinitely with no feedback;
after Add Contact the user has no idea the session was never requested.

### Reproduction

`test/widgets/contacts/session_errors_test.dart`, group `ux-1`. The fake `Telepathy`
throws the backend's own error text from `startSession`/`restartManager`; the
tap and its microtasks run inside `runZonedGuarded` because the test binding
fails a test outright on an unhandled future error, and the verdict must be
the user-visible one.

```
Expected: exactly one matching candidate
  Actual: _TextContainingWidgetFinder:<Found 0 widgets with text containing Runtime configuration has not been applied by the session manager: []>
ux-1: a rejected startSession (RuntimeNotReady) must be shown to the user; the retry button left the row unchanged and the error escaped unhandled: DartError(Runtime configuration has not been applied by the session manager)
```

Attempts failed: 7/7 per test across 5 runs of the file (3 consecutive, 1 with
every core busy, 1 after formatting); each test fails at its own assertion.

### Fix direction

Await the future and show the message where the user is looking:
`try { await telepathy.startSession(...) } on DartError catch (e) { if (context.mounted) showErrorDialog(context, 'Session failed', e.message); }`
at the retry button and the header button; in `_submit`, add the contact,
pop, then await `startSession` and show its error through the navigator's
context (the dialog's own context is unmounted after the pop). A shared
helper that reports a rejected backend call would keep the three sites
consistent; `main.dart:271` (startup `startSession` fan-out) can keep
logging since the manager is not expected to be ready yet.

### Validated against a candidate fix

Candidate: the three sites above changed to `await` + `on DartError` →
`showErrorDialog`. All three ux-1 tests passed; fix reverted.

## ux-2: deleting a contact while on a call with someone else ends that call

**Status: Confirmed.**

### Where

`lib/widgets/contacts/contact_widget.dart` — `_isCallTarget` (48–50) and the
delete path of `_showEditDialog` (trash press at 91, re-check at 100, action
at 107–108: `profilesController.removeContact(...)`,
`telepathy.stopSession(contact: widget.contact)`).

`stop_session` (`internal.rs:421–440`) calls
`remove_desired_contact_infallible` (`runtime/intent.rs:159–169`), which
`advance`s the desired runtime: the live iteration's cancellation token is
cancelled and the revision bumped. `Iteration::drain`
(`runtime/manager/iteration.rs:287–318`) then runs `directory.drain()`
(`directory/state.rs:493–514`), which detaches **every** session and signals
`stop_session`; the active call's controller reports
`CallEnded("The session was stopped")` (the state_lifecycle-2 fix).

### Trigger

1. The user is on a direct call with Alice. Bob's row is idle.
2. The user opens Bob's editor and confirms Delete. `_isCallTarget` is false
   for Bob, so the deletion proceeds.
3. `stopSession(Bob)` replaces the runtime; the drain tears down Alice's
   session; the frontend receives `CallEnded("The session was stopped")`
   and shows "Call failed". Bob is gone, the Alice call is over, and the
   manager cycles `Stopped → Starting → Active` (every contact re-dials).

### Symptom

"Cannot delete a contact while in an active call" is enforced only for the
contact on the call. Removing any other contact silently hangs up the user.

### Reproduction

`test/network_race_audit_test.dart`, `ux-2: deleting a contact while on a
call with someone else is refused`. The `StateController` is in an active
call with Alice; Bob's editor is opened, Delete is pressed and confirmed.

```
Expected: empty
  Actual: ['peer-bob']
ux-2: deleting Bob while on a call with Alice must not reach stopSession, which restarts the runtime and ends the Alice call; stopSession was called for [peer-bob]
```

Attempts failed: 7/7 over 5 runs. The test also asserts the contact stays,
the lock message appears and the Alice call stays active; it accepts a fix
that refuses at the trash press or at the confirmation.

### Fix direction

Frontend: lock deletion while `stateController.hasLiveCall` (any call),
reusing the existing message; the nickname field may stay editable since a
rename does not touch the backend. Backend alternative: make contact
removal retire only that peer's session instead of replacing the whole
runtime (the plan already says "Removing an existing one can replace the
runtime"; replacing it for one contact is what makes the UI guard
necessary). If the backend is changed instead, this test's assertion should
be revisited, because a deletion would then be safe during a call.

### Validated against a candidate fix

Candidate: `_deleteLocked = hasLiveCall || _isCallTarget` used at the trash
press and re-check, with the active/placing message chosen from the
lifecycle. Test passed; fix reverted.

## ux-3: session statuses outlive the manager iteration that created them

**Status: Confirmed.**

### Where

`lib/controllers/state_controller.dart` — `sessions` (40), `updateSession`
(323–326, only ever inserts), `setSessionManager` (295–298, only stores the
state). Consumers: `ContactWidget.build` (213–216, call button on
`online`), `SortedContactsList` (ordering), `RoomDetailsWidget` via
`profilesController`.

On a runtime replacement the drain does not emit `Inactive`: a drained
session is no longer the current entry for its peer, so `session/bootstrap.rs:383–386`
skips `emit_inactive` ("a reset drain … does not own … the Inactive
status"), and `directory.drain()` itself posts no status. The next iteration
reports a fresh status only once it has dialled the peer.

### Trigger

1. Alice is `Connected`; her row shows the address and a call button.
2. `restart_manager`, a network-settings save, an identity switch, or any
   contact deletion (ux-2) replaces the runtime. The frontend receives
   `Stopped`, then `Starting`; every session is already gone.
3. Until the new iteration dials Alice and reports `Connecting`, her row still
   says connected. A call placed in that window: `startCall` →
   `await_runtime_applied` (up to 30 s) → `reserve_call` → `NoSession` →
   `NoSessionForContact` ("Call failed: No session found for contact") if the
   dial has not published yet. The same stale map keeps removed contacts'
   entries, so re-adding a contact shows its pre-deletion status.

### Symptom

After a restart the list looks fully online while nothing is; calls fail
with a misleading "No session found for contact" after a long "Connecting".

### Reproduction

`test/widgets/contacts/session_errors_test.dart`, `ux-3: a manager restart retires the
session statuses the rows show`: Alice connected, row pumped, then
`setSessionManager(Stopped)` and `setSessionManager(Starting)`.

```
Expected: no matching candidates
  Actual: _ElementPredicateWidgetFinder:<Found 1 widget with a semantics label named "Call icon" …>
ux-3: after Stopped/Starting no session exists, so the row must not keep showing Alice as connected with a call button; a call placed now waits for the new runtime and then fails
```

Attempts failed: 7/7 over 5 runs.

### Fix direction

In `setSessionManager`, when the state is not `Active` the previous
iteration's sessions are gone: clear `sessions` (or mark them `unknown`)
before notifying. `Starting` after `Stopped` keeps the map empty until the
new iteration reports. Optionally the backend could report `Inactive` from
the drain itself so other frontends get the same information.

### Validated against a candidate fix

Candidate: `if (state != ManagerState.active) sessions.clear();` in
`setSessionManager`. Test passed; fix reverted.

## ux-4: mute and deafen take effect only after their sound has loaded

**Status: Confirmed** (two surfaces: mute and deafen).

### Where

`lib/widgets/call/call_controls.dart` — mute `onPressed` (365–384):
`bytes = await readSeaBytes(...)`, `otherSoundHandle = await playSoundEffect(...)`,
then `stateController.mute(); telepathy.setMuted(...)`. Deafen (394–416)
has the same shape with `deafen()`/`setDeafened` after the awaits.

`readSeaBytes` is a `rootBundle.load` (platform channel + asset decode) and
`playSoundEffect` opens the output device; the existing tests only cover the
case where `play` *throws*.

### Trigger

1. The user presses Mute. `isMuted` is read as false, then the handler
   suspends on the asset load. The backend has not been told, the icon still
   offers "Mute microphone", the mic is open.
2. The user, seeing no change, presses again. That press also reads
   `isMuted == false` and suspends.
3. The first load completes: `mute()` → muted, `setMuted(true)`, "mute"
   sound. The second completes: `mute()` → unmuted, `setMuted(false)`,
   "mute" sound again. Final state: mic open, two "muted" chimes.

### Symptom

The microphone (or speaker) stays open for as long as the sound takes, and a
double press leaves it open while the user believes it is muted.

### Reproduction

`test/widgets/call/mute_deafen_sounds_test.dart`, `ux-4: mute applies to the state and
backend before the sound loads` and the deafen twin. `rootBundle` loads are
served through a mock message handler; the mute/deafen sound `Completer` is
held open while the rest resolve at once.

```
Expected: true
  Actual: <false>
ux-4: Mute must take effect when pressed; while the sound asset loads the microphone stays open and the icon still offers "Mute microphone", so a second press cancels the first
```

Attempts failed: 7/7 per test over 5 runs. Side observation (no test): the
deafen handler picks its asset from the pre-toggle state
(`isDeafened ? 'deafen' : 'undeafen'`), so deafening plays the "undeafen"
sound and undeafening plays "deafen"; the mute handler gets this right.

### Fix direction

Apply the state change and the backend call synchronously before the awaits
(capture the pre-toggle state to choose the sound), as the hang-up buttons
already do with `beginCallEnding()`. Swap the two deafen sound names.

### Validated against a candidate fix

Candidate: `mute()`/`setMuted` (and `deafen()`/`setDeafened`/`setMuted`)
moved above the awaits, sound chosen from the captured pre-toggle state.
Both ux-4 tests passed; fix reverted.

## Resolution

- **ux-1.** Contact retry, add-contact and manager restart share a helper
  that reports backend errors. Add Contact pops its route before requesting
  the session and reports a rejection through the navigator. The three
  existing ux-1 widget tests and
  `C23: add contact closes before reporting a rejected session start`
  cover immediate and delayed errors. CI's fatal Flutter analysis enforces
  `discarded_futures` and `unawaited_futures` (C24).
- **ux-3.** The state controller clears cached session statuses before
  notifying listeners of any non-active manager state. The Rust and Dart
  `ManagerState` documentation describes when the manager ends its sessions.
  The existing ux-3 widget test checks that a restart removes the stale call
  button and shows the contact as offline.
- **ux-4.** Mute and deafen update the state and backend before loading
  their sounds. Each action uses the sound for the state it just applied.
  The existing ux-4 widget tests hold the audio asset open and verify
  immediate updates. The deafen test also checks both sound choices and
  a second press while the first sound is loading.

The regression tests are in [session_errors_test.dart](../../../test/widgets/contacts/session_errors_test.dart) and [mute_deafen_sounds_test.dart](../../../test/widgets/call/mute_deafen_sounds_test.dart).

## Suspected

| ID | Where | Mechanism | What blocked confirmation |
|---|---|---|---|
| ux-S1 | `main.dart` `acceptCall` + `callState` | an incoming call accepted while an outgoing call is `connecting` overwrites the pending contact (`setPendingContact(contact)` with no operation); the outgoing attempt's `Connected` is then stale and ignored while the backend may have let one call through | the callbacks are local functions in `main()`; not importable |
| ux-S2 | `main.dart` `callState` | a `Connected` callback parked on a slow `readSeaBytes`/`playSoundEffect` is awaited by the Rust controller (`invoke(...).await`), which can delay the following `CallEnded` past the user's next action; the 1 s `callEndedRecently` lockout hides most of the window | same |
| ux-S3 | `screens/settings/sections/profiles.dart` "Set Active" | `switchActiveProfile` failures are only logged; `prepare_switch` refuses while the call slot is `PendingIncoming` (an incoming prompt), which the disabled-state check (`blockAudioChanges`) does not cover | the prompt is modal, so the press is only reachable through keyboard focus traversal; not forced |

## Investigated and ruled out

- **Double-tap dial on the same row.** The first press installs the pending
  target synchronously before any await, so a second press sees `hasLiveCall`
  and refuses; across a frame the button has already swapped to hang-up. The
  existing `contacts_call_target_test.dart` covers the cross-row case.
- **Hang-up during `connecting`/`ending`.** `cancelCurrentStartOperation`,
  `beginCallEnding`, `settleStartAttempt` and the `localHangup` branch in
  `callState` keep a cancelled start from resurrecting or ending a later
  attempt; `end_call` is infallible on the Rust side and bounded by
  `END_CALL_SLOT_RELEASE_TIMEOUT`, so the `ending` gate cannot pin the row.
  The continuation after `await telepathy.endCall()` cannot clobber a newer
  call because `hasLiveCall` stays true (`ending`) until it runs.
- **`RoomJoin` before the pending room is promoted.** `roomJoin` drops events
  while `_activeRoom` is null, but the room controller always emits `Waiting`
  (which promotes) before any `RoomJoin`/`Connected`.
- **Stale chat outside a call.** The core rejects `send_chat` outside a live
  call and drains stale chat at controller start; `ChatStateController`
  clears the conversation on every call change and gates sends on
  `callGeneration`, which the existing `chat_*_race_test.dart` files cover.
- **`AudioDevices.updateDevices` dropping a refresh while one is in flight.**
  The 500 ms periodic refresh re-issues it; no status is lost.
- **Volume sliders applying the backend value after the preferences write.**
  Out-of-order completion would need the platform channel to reorder writes,
  which `SharedPreferencesAsync` does not do.
- **`ChatStateController.messageReceived` notifying only after attachment
  downloads.** `saveToDownloads` never throws; the delay is a latency cost,
  not a lost update.

## Method

Production code in scope was read against the checklist (read-then-await-then-act,
stale tokens, unawaited futures, BuildContext across awaits, listeners and
timers, swallowed errors) together with the Rust entry points each Dart call
reaches, so every finding names the backend path that produces the
user-visible outcome. Tests drive the production widgets and controllers
with fakes only at the `Telepathy`/`SoundPlayer` boundary; interleavings are
forced with held-open `Completer`s (asset loads) and `runZonedGuarded`
(unhandled errors), never with sleeps. Determinism: the file was run five
times (three consecutive, once with every core saturated by busy loops, once
after formatting); every test failed on every run at its named assertion.

## Resolution: ux-2

Fixed in core, not in the UI (phase 3 of the [fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-3-removing-a-contact-retires-only-that-contact)): removing a contact no longer replaces the runtime, so deleting a contact during a call with someone else leaves that call running. The UI keeps its lock on deleting the call's own contact. The Flutter test `ux-2: deleting a contact while on a call with someone else is refused` asserted the UI-lock contract and was deleted; the core and system recreations of facade-1 guard the behavior. See [facade.md](facade.md#resolution-facade-1).
