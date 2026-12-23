---
title: Require the Relay Handshake That Names the Relay
date: 2026-12-22
category: docs/solutions/best-practices/
module: telepathy-core endpoint setup
problem_type: best_practice
component: networking
severity: medium
applies_when:
  - "Changing the relay images, relay configuration or iroh version"
  - "The app stays at Starting or reports Failed with a custom relay"
tags: [iroh, relay, handshake, startup, timeout, system-tests]
---

# Require the Relay Handshake That Names the Relay

Finding: [SEC-017](../../findings/2026-12-19-security-audit/SEC-017-telepathy-accepts-v2-relay-handshakes-whose-sign.md).

## Problem

Relay handshakes before V3 sign a challenge without the relay's URL. A malicious relay the
app dials could pass on another relay's challenge and connect there as the user. iroh accepts
those versions unless `min_relay_protocol_version` is set.

## Solution

Set the minimum to `RelayProtocolVersion::V3`, and bound the wait to come online. Otherwise
an old relay leaves the app at Starting forever. The bound applies once a relay has reported a failure. A
network that is only slow keeps its endpoint.

## Pitfalls

- A relay offers V3 only from iroh-relay 1.6.0 and only when `relay_urls` lists the exact
  address clients dial. The test relay has three, one per launcher.
- iroh drops a relay's `last_error` when it dials again. Reading the status at the deadline
  often finds nothing, so the wait has to remember failures as they happen.
- Under tokio's paused clock, a new dial over real sockets times out at once and hides the
  real failure. Jump to the deadline with `advance` instead of letting the clock run.
- Browsers hide the HTTP status, so a web build reports a WebSocket error instead of the
  version mismatch.
