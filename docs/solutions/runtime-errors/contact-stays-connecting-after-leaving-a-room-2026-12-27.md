---
title: A Contact Kept Showing a Dial After the User Left the Room
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-core sessions
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "After leaving a room, an offline contact that is a member of it shows a spinner that never stops"
  - "The contact has no button to connect until the session manager restarts"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/session/connect.rs
  - lib/widgets/contacts/contact_widget.dart
tags: [rooms, session-status, dial, cancellation]
---

# A Contact Kept Showing a Dial After the User Left the Room

Finding: MS-ROOMS-04 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

A room dial tells the frontend `Connecting`. A dial that failed followed it with `Inactive`, but one
that ended because the user left the room said nothing. The app shows the retry button only for an
inactive contact.

## Solution

Both ways in which leaving a room ends its dial report `Inactive`. The directory still drops the
status when a newer dial or a session speaks for the contact.

## Pitfall

Every path out of a dial that has reported `Connecting` has to report how it ended, also a
cancellation. Only the end of the manager's lifetime needs no status, because the app clears them all
then.

## Tests

- `room::members::pending_dials::leaving_a_room_ends_the_connecting_status_of_a_member_still_being_dialed`
- `room::members::pending_dials::a_member_that_answers_after_the_user_left_ends_its_connecting_status`
