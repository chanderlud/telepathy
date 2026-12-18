---
title: Network race audit — flutter-2 findings (third wave)
date: 2026-12-18
module: telepathy (Flutter)
tags: [race-hunt, flutter, rooms, chat, settings, async-hygiene]
problem_type: race-condition
---

# Network race audit: flutter-2 (third wave)

Scope: a second pass over the Flutter app — `widgets/contacts/room_widget.dart`,
`widgets/call/*`, `widgets/chat/*`, `screens/home`, `screens/settings/sections/*`
and the controllers `state_controller.dart`, `profiles_controller.dart`,
`chat_controller.dart`, `network_settings_controller.dart` — against the same
checklist as the first wave, skipping everything `flutter-ux.md` already
reports or rules out.

**No finding was confirmed in this wave.** Every candidate that looked like a
race on the Dart side turned out to be unreachable from the user's side or to
be guarded by the backend, so there is no `test/network_race_audit_2_test.dart`:
a test file with nothing to reproduce would misreport the audit. No production
code was changed.

## Summary

| ID | Status | Where | Mechanism | Test | Attempts failed |
|---|---|---|---|---|---|
| flutter-2-S1 | Suspected | `lib/widgets/call/call_controls.dart` `_toggleScreenshare` | after `await actions.videoCapabilities()` the `Unavailable` branch calls `_showUnavailable` with no `currentCall()`/`mounted` check, so `showErrorDialog(context, …)` runs on a disposed `State` context when the call ended and the panel closed during the query | — | not forced |
| flutter-2-S2 | Suspected | `lib/controllers/chat_controller.dart` `messageReceived` | attachment downloads that outlast their call re-add `files` entries after `_clear()` emptied the map; an image cache entry (bounded at 50) leaks per late attachment with nothing referring to it | — | no user-visible outcome to assert |
| flutter-2-S3 | Suspected (unreachable today) | `lib/widgets/contacts/room_widget.dart` `_showEditDialog` delete path | `isCallTarget` is read at the trash press and not re-checked after `await _confirmDelete`, unlike the contact path; a room that became a call target while the confirmation is open would be deleted | — | no path makes a room a call target while a modal dialog is up |

## flutter-2-S1: screenshare capability error shown on a disposed context

**Status: Suspected.**

### Where

`lib/widgets/call/call_controls.dart` `_toggleScreenshare`: `canStart()` /
`currentCall()` are re-checked after `isSourceConfigured` and `requestDisplay`,
but the `VideoCapabilityAvailability_Unavailable` and `sendSources` branches
run straight after `await actions.videoCapabilities()` and call
`_showUnavailable` → `showErrorDialog(context, …)` with the `State`'s own
`context`.

### Trigger / Symptom

The call ends (remote hang-up → `endOfCall()` → the call panel and its
controls are unmounted) while `videoCapabilities()` is in flight; the query
then reports `Unavailable` and the handler looks up a navigator from a
deactivated element. The user sees an unhandled exception in the console
instead of the explanation dialog, which is moot since the controls are gone.

### What blocked confirmation

The outcome is a console error for a dialog nobody was waiting for; it is a
hygiene fix (`if (!currentCall()) return;` before the two early branches, or
`if (!mounted) return;` inside `_showVideoError`), not a user-visible race worth
a red test. Not forced.

## flutter-2-S2: late attachment downloads repopulate the file cache

**Status: Suspected.**

`ChatStateController.messageReceived` adds the message synchronously, then
awaits `saveToDownloads` per attachment, then `_addFile`, `clearAttachments`,
`notifyListeners`. If the call ends during a download, `_adoptCall(null)` runs
`_clear()` (messages, attachments, `files`, `_imageKeys`); the continuation
then re-inserts the `files` entry for a message that no longer exists. The map
is capped at 50 images, so the leak is bounded and nothing renders it. The
first wave recorded the same method as a latency cost only.

## flutter-2-S3: room deletion is not re-validated after its confirmation

**Status: Suspected, unreachable today.**

`RoomWidget._showEditDialog`'s trash handler reads `isCallTarget` once, awaits
`_confirmDelete`, then calls `profilesController.removeRoom(widget.room)` with
no second check — the read-then-await-then-act shape the contact path fixed
("The lock is checked again because the confirmation stays open for as long
as the user likes: a call from this contact can be accepted above it"). Rooms
have no incoming-call path (`acceptCall` resolves a `Contact`, and only the
room controller emits `Waiting`), and the confirm dialog is modal, so no
user action can make the room a call target while it is open. If rooms ever
gain an incoming path, add the re-check and a test then.

## Investigated and ruled out

- **Joining a room twice / double tap.** The row installs `setPendingRoom`
  synchronously before any await and swaps to the hang-up button; a second
  press sees `hasLiveCall` and is refused.
- **Leaving while the join is in flight.** `cancelCurrentStartOperation`,
  `beginCallEnding`, `endOfCall` (keeps the target in `Ending` while
  `_startRequestPending`), then `settleStartAttempt` returns the row to idle
  only after the start future settled. A start that rejects after the local
  hang-up shows no dialog (`callLifecycle != connecting`).
- **Incoming call while a room join is pending.** `acceptCall` refuses on
  `hasLiveCall`, which covers `connecting`.
- **Renaming or deleting a pending or active room.** Both locked; rename at
  Save (synchronous), delete at the trash press (see S3 for the missing
  re-check).
- **`roomJoin`/`roomLeave` against a stale room.** Both mutate
  `_activeRoom?.online`; `endOfCall` clears the set for both the pending and
  the settled branch, and `onStartAccepted: target.online.clear()` runs only
  while still `connecting`, so it cannot wipe members that already joined.
- **Chat during a call transition.** `messageReceived` is emitted only from
  the live call controller loop after `Connected`; the frontend promotes
  synchronously inside the `Connected` callback before its sound await, so
  `active` is always true when a message arrives. A send's error dialog is
  gated on `mounted` and `callGeneration`; a failed send keeps the draft.
- **Attachments across calls.** `addAttachmentFile` re-checks `generation`
  after `compute`; `addAttachmentMemory` checks synchronously.
- **Network settings save while `Starting`/`Failed`.** The button waits on
  `restartManager()`; the unbounded wait is `runtime-1` (already reported).
  A call accepted during `saveNetworkConfig()` makes `restartManager` fail
  with `ManagerRestartDuringCall`, which the catch surfaces as a dirty form
  with the backend's text — correct behaviour.
- **Device changes while a call is active.** Every device and test control
  is gated by `blockAudioChanges`, which covers `connecting`, `active`,
  `ending` and the audio test; the audio test holds the call slot, so no
  incoming prompt can be accepted above it.
- **Profile deletion of the active profile during a call.** The button is
  disabled by `blockAudioChanges && isActive`; if a call is accepted above
  the open confirmation, `prepareIdentitySwitch` refuses and the dialog
  shows "Could not delete profile".
- **`switchActiveProfile` setting `_activeProfile` before `commit`.** `commit`
  calls `replace_desired_runtime_infallible` first, so the backend already
  wants the new identity when the readiness wait fails; the frontend and the
  backend agree. Only the log line ("frontend active profile left unchanged")
  is wrong.
- **`saveRooms`/`saveContacts`/`removeRoom` ordering.** All storage writes go
  through `_enqueue` and serialise from the current in-memory profile.
- **Listeners, timers, contexts.** `CallControls` cancels its
  `videoFailures` subscription and disposes `PeriodicNotifier`; the 2 s save
  toast timer and `disableCallsTemporarily`'s timer guard `mounted` or touch
  no listeners; `RoomWidget`/`ContactWidget` guard `mounted` after their
  dialog awaits.

## Method

Each Dart await in scope was traced to the Rust entry point it reaches and
checked for a reachable interleaving before any test was written; the three
candidates above are the ones that survived the code read but failed the
reachability or user-visibility bar. No sleeps, no production changes.
