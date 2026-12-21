---
title: Bound facade waits for runtime readiness
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-core runtime intent
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "Restarting before the manager starts blocks later CLI commands"
  - "Committing before the manager starts holds the session gate and call slot"
root_cause: async_timing
resolution_type: code_fix
related_components: [session-manager, identity-switch, cli]
tags: [runtime-readiness, manager-start, timeout, identity-switch]
---

# Bound facade waits for runtime readiness

Only a running manager can apply a runtime revision. An unbounded wait before
the first spawn leaves a CLI restart holding the command loop and a prepared
switch holding both of its leases. Waiting for startup has the same failure
mode when endpoint setup stalls.

Store the start latch on `RuntimeIntent` so a prepared switch can check it
before installing the target identity and contacts. Check it before restart
advances the revision or session start registers a contact. All facade
readiness waits use `RuntimeIntent::await_runtime_applied` and its 30-second
bound. The bound covers readiness. Dial-queue submission, call negotiation,
and room setup retain their own lifecycle rules.

Keep the wait revision-specific to preserve the errors for supersession,
setup failure, and manager shutdown. A refused pre-start commit releases
both leases on return. C17 checks refusal, desired runtime and lease release.
C18 holds the manager in `Starting` across the production deadline.
