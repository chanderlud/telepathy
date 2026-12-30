---
title: Removing a Contact Replaced the Whole Runtime and Ended Calls With Other Peers
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-core runtime intent
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "Deleting any contact during a call ends the call with a different peer (\"The session was stopped\")"
  - "Deleting one contact restarts the manager and re-dials every contact"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - runtime-intent
  - session-directory
  - session-manager
tags: [contact-removal, runtime-revision, peer-scope, stop-session, race-hunt]
---

# Removing a Contact Replaced the Whole Runtime and Ended Calls With Other Peers

Findings: ux-2 / facade-1 of the
[2026-12-18 network race audit](../../findings/2026-12-18-network-race-audit/README.md),
fixed by phase 3 of the
[fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-3-removing-a-contact-retires-only-that-contact).

> **Updated 2026-12-26.** The peer's token also stands for its revision now. A start remembers the token
> it was recorded under, and a contact that was removed and added back has another one.

## Problem

`TelepathyHandle::stop_session`, which the app calls when a contact is deleted,
removed the contact from the desired runtime and advanced its revision. That
cancelled the manager iteration and drained every session, so a call with any
other peer ended with "The session was stopped", the manager cycled
`Stopped → Starting → Active`, and every contact was dialed again. The app only
refused to delete the contact on the call, so deleting anyone else hung the user up.

The revision bump also did real work, which a plain "do not advance" would lose:
a start that recorded the contact before the removal was refused when it
submitted (`submit_if_current`), and the iteration's cancellation ended the
removed contact's in-flight dial and parked accept.

## Fix

The revision mechanism is scoped to one peer (`rust/telepathy-core/src/engine/runtime/intent/`):

- `RuntimeIntent` keeps a peer revision and a peer token per peer, the token a
  child of the runtime revision's token. `retire_contact` (called by
  `stop_session`) drops the contact and its peer entry and cancels its token,
  without calling `advance`. Peer revisions come from a counter that never
  resets, so a recreated entry never matches a start recorded before the removal.
- A peer's entry lives only while the peer is a desired contact or a worker
  holds its `PeerScope` guard. Accepts take the scope before the contact check,
  so a refused stranger's entry is dropped with its worker instead of staying
  until the next runtime replacement.
- `record_start` captures the peer revision and `submit_if_current` checks it,
  exactly as it checks the runtime revision.
- Dial workers take their token when launched (only while the contact is still
  desired), accept workers when the connection arrives, and room dials at launch
  (rooms admit non-contacts, so a removal before the launch does not affect it).
  Each races its token through connect and the `Connecting` wait, and `admit` refuses a session whose token was cancelled.
- `stop_peer` still removes the session and releases a pending slot for the
  peer in one directory turn, and now also cancels the peer's deferred
  candidate and parked prompt, ends a call held for it, and clears its received and
  withdrawn offers and its direct attempt.
- Because the removed peer's attempt is cleared, adding the contact back starts
  a new attempt while the old dial may still be exiting. The iteration defers
  that start (`dial_deferred_behind_retiring_worker`) and launches it when the
  old worker exits, instead of coalescing it into a worker that completes only
  its own attempt.

The UI keeps its lock on deleting the call's own contact; deleting the peer you
are calling would end that call through the peer-scoped path anyway.

## What changed for tests

`ClientHarness::stop_session_and_wait_for_runtime` became `remove_contact`, and
`RevisionCycles(n)` counts no longer include removals. Tests that used a
removal to restart a client during a room now rely on the room re-dialing the
removed member, which is what a transport drop looks like. The collision test
for a parked bystander accept drained through `restart_manager` until the contact
lookup it parked in was removed on 2026-12-22. The Flutter
ux-2 test was deleted: it asserted the UI-lock fix this change makes unnecessary.

## Prevention

Scope an invalidation to what it invalidates. A per-peer change gets a per-peer
revision and token; reserve runtime replacement for changes that affect every
session (identity, restart).

## Test coverage

In `rust/telepathy-core/tests/core_integration_test/`:

- `race_audit_facade_removing_bystander_contact_ends_active_call` and the system
  test `test_race_audit_removing_bystander_contact_keeps_active_call` (the
  reproductions, now passing).
- `contact_removal_supersedes_a_start_recorded_before_it` (C9),
  `contact_removal_with_a_dial_in_flight_then_re_add_connects` (C10) and
  `a_contact_removed_during_its_handshake_is_refused` in `session/admission.rs`
  (C11).
- `a_session_whose_scope_was_cancelled_is_not_published` in `rust/telepathy-core/src/engine/directory/tests/task/answers.rs` (C12).
- The unit test `retiring_a_contact_supersedes_only_its_own_recorded_start` in
  `rust/telepathy-core/src/engine/runtime/intent/`.
