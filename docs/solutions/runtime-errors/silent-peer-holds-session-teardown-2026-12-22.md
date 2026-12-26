---
title: A Contact That Never Opened Its Stream Held Shutdown
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-core session startup
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "shutdown, a manager restart or an identity switch never returns while a contact is connected but silent"
  - "end_call returns after five seconds and the call slot stays taken"
  - "A call to the contact rings until the user hangs up"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/session/idle.rs
tags: [session, teardown, shutdown, quic, control-stream, cancellation]
---

# A Contact That Never Opened Its Stream Held Shutdown

## Problem

A session starts by opening the control stream or accepting the one its peer opens. That wait did not
watch `stop_session`. A saved contact that connected and never opened the stream kept the session
waiting, and the manager waits for its sessions when it stops.

Found while the fixes for the [security audit](../../findings/2026-12-19-security-audit/README.md) were
built. It is not one of the audit's findings.

## Solution

`session_outer` races the stream against `stop_session` and returns when the session is stopped.

The session is published before it has the stream, so the user can start a call on it. The wait therefore also
watches for a hang-up. It releases exactly that outgoing call, whose slot closes a web microphone opened for
it, and goes on waiting. A call that a replaced session still runs is left to that session.

The wait ends after 12 s, as long as a caller waits for an answer. The offer is sent on that stream, so no other
deadline applies to the call. The session then retires, which closes the connection and reports the end.

## Tests

`shutdown_does_not_wait_for_a_contact_to_open_its_stream` in `session/stalled_peer.rs` connects a
scripted contact that opens no stream, then shuts down.
`a_hang_up_does_not_wait_for_a_contact_to_open_its_stream` starts and ends a call on such a session, then
places the next one. `a_call_ends_once_when_the_contact_never_opens_its_stream` waits the call out.

## Prevention

Every wait for a peer needs a branch for the session's own cancellation and one for the user's hang-up, including the waits before the
message loop starts. [A peer that stops reading](peer-that-stops-reading-holds-the-call-2026-12-22.md)
is the same mistake on the write side.
