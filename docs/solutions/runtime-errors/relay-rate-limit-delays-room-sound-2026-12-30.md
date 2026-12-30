---
title: Over a Relay With a Rate Limit the Sound of a Room Arrived Later and Later
date: 2026-12-30
category: docs/solutions/runtime-errors/
module: telepathy-core endpoint
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "In a room over the public relays, each minute of talking adds seconds to the delay of the sound"
  - "A member that comes back to a room gets no answer for ten seconds or longer while somebody talks"
  - "The relay client logs that the relay is rate-limiting this endpoint"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/runtime/endpoint/relay_window.rs
  - rust/telepathy-core/src/internal/runtime/endpoint.rs
  - rust/telepathy-core/src/internal/session/mod.rs
tags: [relay, rate-limit, congestion-control, bufferbloat, datagrams, latency, rooms, iroh, quic]
---

# Over a Relay With a Rate Limit the Sound of a Room Arrived Later and Later

Finding: MS-ROOMS-28 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

The app uploads the sound of a room once for each member, about 35 kB/s for each. The public relays read
about 50 kB/s from one endpoint, so a room with two relayed members is already over the limit.

A relay enforces its limit by reading the endpoint's TCP connection more slowly. It drops nothing. QUIC runs
inside that connection with Cubic, which reacts only to loss, so its window kept growing and the sound
queued in the TCP connection. Everything else for these members, such as the answer to an offer, waited in
the same queue.

## Solution

`RelayWindow` wraps Cubic and puts an upper limit on its window. The limit applies only on a path through a
relay, and only after a relay has told this endpoint that it is limited. It keeps the queue at about 150 ms.
If a round trip takes longer than that, the window shrinks in proportion, and otherwise it grows by a packet.

What does not fit into the window waits in QUIC's datagram buffer. That held 1 MiB, about 30 seconds of
sound, and now holds 8 KiB, about 250 ms. When it is full the oldest frame is dropped, so the listener
hears gaps. Control messages use what space the frames leave in each packet.

## What did not work

- A smaller datagram buffer alone. The buffer was almost empty, because Cubic passed everything on.
- BBR3, which noq also has. It keeps the queue short, but it would replace Cubic on direct paths too.

## Pitfall

A controller cannot see whether its path goes through a relay. The session marks it once a second, through
`Connection::congestion_state`, whose copy shares the mark with the controller in use. iroh counts the
relay's notice in `relay_conns_ratelimited`. Without iroh's `metrics` feature, which the browser build has to
turn on, that counter always reads zero.

## Limits

- The room still sends more than the relay takes, so frames are missing. At 50 kB/s each of two members
  gets about 78 of 100 frames, and each of five about 30. Relays without this limit are
  [issue #202](https://github.com/chanderlud/telepathy/issues/202).
- Sound goes before a screen share. On a relay with this limit a share gets less than before, 17 instead of
  32 kB/s in a direct call. It needs about 500 kB/s.
- A relay older than iroh 1.0.4 sends no notice, and the window then stays as it was.
- After an outage of 600 ms or longer, sound that used to arrive late is dropped. With the codec off this
  starts at 300 ms.

## Tests

- `room::limited_relay::a_relay_that_limits_the_app_delays_neither_the_sound_nor_the_answers_of_a_room`
- The unit tests in `relay_window.rs`
