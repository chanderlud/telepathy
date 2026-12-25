---
title: Room Members Shown as Anonymous or Listed After Leaving
date: 2026-12-25
category: docs/solutions/ui-bugs/
module: Flutter rooms
problem_type: ui_bug
component: frontend_stimulus
severity: low
symptoms:
  - "The room dialogs show Anonymous or a shortened peer ID for a saved contact"
  - "A room member who reconnected stays online after leaving, and the count is too high"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - lib/controllers/profiles_controller.dart
  - lib/models/room.dart
  - test/support/fake_contact.dart
tags: [flutter, rooms, contacts, peer-id, test-fakes]
---

# Room Members Shown as Anonymous or Listed After Leaving

Findings: API-06 and REV-05 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

`ProfilesController.contacts` is keyed by contact ID, a random UUID. Two dialogs looked
contacts up in it by peer ID and never found one. The test fake used one value for both IDs,
so the tests passed.

A member who reconnects joins on the new connection before the old one is reported gone. The
online members were a list, so the member was added twice and removed once.

## Solution

`contactWithPeerId` looks a contact up by peer ID, and `Room.online` is a set.

## Prevention

- Give a fake different values for two IDs that differ in production. `FakeContact` takes a
  `peerId` for this.
- Expect a second `RoomJoin` for a member who is already in the room.
