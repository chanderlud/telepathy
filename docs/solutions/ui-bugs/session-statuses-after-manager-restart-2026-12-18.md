---
title: Manager transitions retire cached session statuses
date: 2026-12-18
category: docs/solutions/ui-bugs/
module: Flutter contact and room status
problem_type: ui_bug
component: frontend_stimulus
severity: medium
symptoms:
  - Contacts stay connected during a manager restart and offer calls that fail.
root_cause: stale_state
resolution_type: code_fix
related_components:
  - lib/controllers/state_controller.dart
  - rust/telepathy-core/src/types/event.rs
tags: [flutter, session-manager, session-status, widget-test]
---

# Manager transitions retire cached session statuses

The manager drains all sessions when its active iteration ends. The
directory has already removed those sessions by the time their workers
finish, so the frontend receives no individual `Inactive` reports for them.

`ManagerState` documents that leaving `Active` ends the iteration's
sessions. On every non-active state, `StateController.setSessionManager`
clears cached session statuses before notifying the contact and room lists.
New session updates rebuild the cache as the manager starts sessions again.

The ux-3 test connects a contact, drives the manager through
`Stopped` and `Starting`, and verifies the row goes offline and loses its
call button. [Widget test](../../../test/widgets/contacts/session_errors_test.dart)
