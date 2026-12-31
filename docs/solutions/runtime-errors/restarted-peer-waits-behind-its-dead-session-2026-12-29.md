---
title: A Peer That Was Killed and Started Again Waited Behind Its Dead Session
date: 2026-12-29
category: docs/solutions/runtime-errors/
module: telepathy-core session bootstrap
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A call placed right after the app was force-stopped and opened again ends with '… did not respond to the call', and the contact never sees it"
  - "The contact logs session_collision_deferred_candidate and session_candidate_message_buffered, and about half a minute later TransportRecv on the old session"
  - "The contact keeps showing a call with an app that was killed for half a minute"
  - "After the first fix: a call with a peer whose device slept for ten seconds ends with 'The call ended unexpectedly', and the contact logs session_silent_beside_newer_connection"
root_cause: missing_workflow_step
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/session/state/peer_silence/mod.rs
  - rust/telepathy-core/src/engine/session/state/
  - rust/telepathy-core/src/engine/session/bootstrap.rs
tags: [session-collision, deferred-candidate, force-stop, restart, suspend, keep-alive, liveness, android, mutation-campaign]
---

# A Peer That Was Killed and Started Again Waited Behind Its Dead Session

Finding: MS-CALLS-25 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/calls.md).

## Problem

A connection that arrives while a session of the same peer exists is parked behind that session,
unless the tie-break of a collision prefers it (the side with the lower key keeps the connection
it dialed). A process that is killed closes nothing. When it starts again and dials, a contact with
the lower key parked the new connection behind the session of the dead process, until the transport
gave that one up about half a minute later. A call offer in that time was buffered, never shown
and withdrawn by its caller after twelve seconds.

## Solution

A peer dials only while it has no session. So a newer connection behind a connection that stays
silent comes from a peer that has lost the older one, as long as the peer is there at all.

- A connection that is parked challenges the session ahead of it and leaves it a weak handle to
  itself.
- The session's connection monitor watches the count of received datagrams of both connections.
  The transport of each side pings after five seconds without one, so a peer that is there is
  heard at least that often. The monitor closes the session's connection when the peer has been
  silent on it for eight seconds, counted from its last datagram, was heard on the newer
  connection later than 5.5 s into that silence, and the newer connection still waits. The
  session ends as on a connection that timed out, and the parked connection takes its place with
  the offer it buffered.
- A peer that is silent on both connections is away, and its session waits. When the newer
  connection was silent for eight seconds itself and is heard again, the session's connection
  gets eight seconds from then.
- A datagram after the challenge answers it for good. Two dials that crossed leave a connection
  parked for the whole session, and a gap in the network must not move that session later.

## Pitfalls

- iroh 1.6 offers no ping for a connection, and a `KeepAlive` on the control stream is out of
  protocol while a prompt is open. The count of received datagrams in `Connection::stats` is the
  one sign of life that needs nothing from the peer's app.
- Close the connection and leave the session alone. Stopping the session tells the user "The
  session was stopped" for a call on it, where a lost connection says "The call ended
  unexpectedly".
- Only a session that a newer connection waits behind may be closed for silence. Without one the
  transport's own timeout decides, which bears gaps of up to half a minute.
- A newer connection that waits does not show that the peer is there. A device that sleeps and a
  network that is down silence both connections, and the first version of this fix ended a live
  call after eight seconds of that. Ask where the peer was heard after the silent connection's
  ping had left.
- The counts are sampled once a second, so two changes are known to be more than five seconds
  apart only when six samples lie between them. That is the 5.5 s.
- A next run that connects within a second of the first run's last datagram has its first ping
  answered before the 5.5 s. The session is then given up at the second ping, about 10.6 s after
  the new connection arrived. Tests that need the prompt within an offer's ten seconds start the
  second run two seconds after the kill.
- A process that is killed can be played in a test by a client on a runtime with one worker thread
  that the test blocks. Dropping the client or its runtime would close its connections. A peer
  that is away from two connections needs both on runtimes that the test blocks.

## Test coverage

In `session/restarted_peer.rs` of the core integration suite:

- `a_peer_that_was_killed_and_started_again_can_call_a_contact_that_sorts_first`
- `a_peer_that_was_killed_and_started_again_can_call_a_contact_that_sorts_last`
- `a_call_with_a_peer_that_was_killed_ends_when_the_peer_is_back`
- `a_session_whose_peer_answers_late_keeps_its_place_before_a_newer_connection`
- `a_session_heard_beside_a_newer_connection_survives_a_later_silence`
- `a_silent_session_keeps_its_place_once_the_newer_connection_is_gone`
- `a_session_whose_peer_is_away_from_both_connections_waits_for_it`
- `a_call_with_a_peer_that_is_away_from_both_connections_goes_on`

The unit tests of `PeerSilence` in `rust/telepathy-core/src/engine/session/state/peer_silence/mod.rs` pin the limit, the 5.5 s, the return
of a peer that was away and what answers a challenge.
