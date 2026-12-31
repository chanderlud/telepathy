---
title: A Room Member Saved as a Contact Stayed Online After It Had Gone
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core sessions
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "A contact that was saved during a room shows as connected although it is offline"
  - "The session with such a contact ends when the room does"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/session/bootstrap.rs
  - rust/telepathy-core/src/engine/session/idle.rs
tags: [rooms, contacts, session-status, placeholder]
---

# A Room Member Saved as a Contact Stayed Online After It Had Gone

Finding: MS-ROOMS-18 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

The session of a room member that is no contact starts with a placeholder contact. It ends with the
room, and its end is not reported. The session read that from the placeholder for as long as it ran,
also after the user had saved the member.

## Solution

The session asks for the contact as it is now, which it already did for the contact's name.

## Tests

`room::members::unsaved_member::a_member_saved_during_the_room_keeps_its_session_and_shows_its_end`
