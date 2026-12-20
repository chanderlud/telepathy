---
title: Contact session actions report backend errors
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: Flutter contact and session manager actions
problem_type: runtime_error
component: frontend_stimulus
severity: medium
symptoms:
  - Retry and Restart Session Manager give no feedback when the backend rejects the request.
  - Add Contact closes and leaves the new contact with no explanation if its session fails to start.
root_cause: async_error_handling
resolution_type: code_fix
related_components:
  - lib/core/utils/dialog_utils.dart
  - lib/widgets/contacts/add_entry_dialog.dart
  - lib/widgets/contacts/contact_widget.dart
  - lib/widgets/contacts/contacts_list.dart
tags: [flutter, futures, session-manager, error-dialog, widget-test]
---

# Contact session actions report backend errors

The contact and manager actions discarded the futures returned by
`startSession` and `restartManager`. A surrounding synchronous catch could
handle invalid contact input while a later session rejection still escaped.

`reportBackendError` awaits the bridge call and shows its `DartError` while
the reporting context is mounted. Add Contact validates and saves the
contact, pops its route, then uses the navigator's context to report a
session error. The session can wait for runtime readiness while the
contact list remains usable.

The ux-1 tests check error dialogs on all three actions. C23 holds the
session request open until the Add Contact form has unmounted, then rejects
the request and checks for the backend message. Flutter analysis enforces
`discarded_futures` and `unawaited_futures` (C24). [Widget tests](../../../test/widgets/contacts/session_errors_test.dart)
