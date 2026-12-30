---
title: Room uplink tombstones must pin the removed connection, not its stable_id
date: 2026-12-01
category: docs/solutions/runtime-errors/
module: telepathy-core room audio connections
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A peer that leaves and rejoins a room is shown as joined but never receives the local user's audio (suspected; depends on allocator address reuse)"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - room-controller
  - room-audio-input
tags: [room-races, aba, stable-id, connection-registry, room-audio]
---

# Room uplink tombstones must pin the removed connection, not its stable_id

Finding: [protocol_transport-3](../../findings/2026-12-01-core-race-hunt/protocol_transport.md)
(cross-referenced as room_controller-5 in [room_controller.md](../../findings/2026-12-01-core-race-hunt/room_controller.md)).

## Problem

`RoomConnectionRegistry` (`engine/media/connections/room_uplink.rs`) hands new room connections
to the shared audio uplink (`DynamicConnection`) and records removals as
tombstones. The tombstones were `Connection::stable_id()` values kept in a
`HashSet<usize>` for the life of the room. In noq, `stable_id()` is the heap
address of the connection state, so it is only unique among *live*
connections. Once a removed connection was dropped, the allocator could give
the same address to a peer's reconnect. The uplink would then treat the new
connection as removed and never send it audio, even though the peer had been
admitted to the room.

## Solution

- A tombstone now holds a clone of the removed `Connection`. While the clone
  exists, its address cannot be handed to another connection, so an id match
  against a tombstone always means the same connection.
- `DynamicConnection::send` drains `pending` first, then takes all tombstones
  (`take_removed`), filters both the new and the active connections, and drops
  them. A tombstone therefore lives only until the next uplink frame, never
  for the life of the room.

The drain order keeps removals race-free. A connection removed before the take
is filtered on this frame. A connection removed after the take is still in the
uplink's own list and is filtered on the next frame.

## Why no deterministic test

The failure needs the allocator to reuse an exact address, which the public
API cannot force. The room controller's own maps (`connections`,
`peer_connections`) were checked as well. They are safe: every id they compare
belongs to a connection that the map entry, or the room handshake that sends
`Leave`, keeps alive.

## Prevention

- Treat `Connection::stable_id()` as an identity only while you hold the
  connection. Anything that outlives the connection, such as tombstones,
  caches or logs used for matching, must hold the connection or use its own
  monotonic id.
