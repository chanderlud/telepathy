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
  - rust/telepathy-core/src/engine/runtime/endpoint/relay_window/mod.rs
  - rust/telepathy-core/src/engine/runtime/endpoint/mod.rs
  - rust/telepathy-core/src/engine/session/state/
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
Every 200 ms, if the mean round trip was longer than that, the window shrinks in proportion, and otherwise it
grows by a packet.

What does not fit into the window waits in QUIC's datagram buffer, which holds 1 MiB, about 30 seconds of
sound. The audio sender therefore leaves a frame out when more sound waits there than the path takes in 100 ms
(`SoundBacklog`). The listener hears gaps. Control messages use what space the frames leave in each packet.

## Why the numbers are what they are

- **All connections adjust at the same times.** They share one queue in front of the relay. With a rhythm of its
  own, a connection that always met the peaks of that queue yielded to the others for good, and one of three
  equal members got 28 frames a second while the others got 65.
- **One packet of growth.** All members grow at once, so with two packets each the queue of three or five members
  swung up to a second. With half a packet or less the shares were unequal again.
- **100 ms of sound.** The sender leaves out the new frame, because noq drops an old one only when its buffer is
  full. What waits then takes longer to leave when the window shrinks. With 250 ms, counted at the current rate,
  the sound of five members was 0.9 s old. With 100 ms, counted at a smoothed rate, it is 0.3 s old.

## What did not work

- A smaller datagram buffer alone. The buffer was almost empty, because Cubic passed everything on.
- A smaller datagram buffer behind the limited window. It has one size for all paths, and with 8 KiB a direct
  path lost sound in a burst that 1 MiB had bridged.
- BBR3, which noq also has. It keeps the queue short, but it would replace Cubic on direct paths too.

## Pitfall

A controller cannot see whether its path goes through a relay. The session marks it once a second, through
`Connection::congestion_state`, whose copy shares its state with the controller in use. The audio sender finds the
limit the same way. iroh counts the relay's notice in `relay_conns_ratelimited`. Without iroh's `metrics` feature,
which the browser build has to turn on, that counter always reads zero.

## Limits

- The room still sends more than the relay takes, so frames are missing. At 50 kB/s each of two members gets
  about 75 of 100 frames, each of three about 50 and each of five about 30. Relays without this limit are
  [issue #202](https://github.com/chanderlud/telepathy/issues/202).
- A member whose round trip is much longer than that of the others gets less.
- Sound goes before a screen share. On a relay with this limit a share gets less than before, 18 instead of
  33 kB/s in a direct call. It needs about 500 kB/s.
- iroh never takes the notice back. After one, the limit can apply on every relayed path of the endpoint, through
  any relay, while its queue is too long.
- The notice came with iroh-relay 1.1.0. Behind an older relay the window stays as it was.

## Tests

- `room::limited_relay::a_relay_that_limits_the_app_delays_neither_the_sound_nor_the_answers_of_a_room`
- `members_with_the_same_round_trip_get_the_same_share_of_the_relay`,
  `a_burst_of_sound_arrives_whole_on_a_direct_path` and the other tests in `relay_window.rs`
