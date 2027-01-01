---
title: Keep Peer IDs out of DNS
date: 2026-12-29
category: docs/solutions/best-practices/
module: telepathy-core endpoint setup
problem_type: best_practice
component: networking
tags: [iroh, pkarr, dns, privacy]
---

# Keep Peer IDs out of DNS

## Problem

The native iroh N0 preset looks up a peer with a DNS TXT query. The name
contains the Peer ID in z-base-32. Adding an HTTPS resolver alongside DNS
still discloses the ID because iroh queries its lookup services concurrently.

## Solution

Start with the empty preset in [endpoint setup](../../../rust/telepathy-core/src/engine/runtime/endpoint/mod.rs).
Use the same PKARR server for publication and resolution. Older clients already
publish signed packets there, so they remain discoverable without a DNS fallback.
A self-hosted server must handle both PUT and GET at the configured path.

Native builds use [a client of their own](../../../rust/telepathy-core/src/engine/runtime/endpoint/discovery/mod.rs)
for this. iroh's follows a redirect to HTTP and connects to a plain HTTP relay that a contact names, and both
show Peer IDs. See [the write-up](../runtime-errors/discovery-server-that-hangs-or-redirects-2026-12-30.md).

## Upgrades

An app that had a custom DNS server, or custom servers at public `http://` addresses, no
longer uses them from its first start on. For each kind of server it uses the saved
addresses that are still allowed, and n0's servers if none is left. So n0 can see the
Peer IDs that such a user looks up until they enter an `https://` address. A contact
whose record is only on a private server is not found until the app uses the PKARR
address of that server. The notice at the start names the change and opens the network
settings. It returns at each start while a saved address is not allowed. A removed DNS
server alone is named once.

The CLI has no such notice. It fails at startup on a public `http://` address and on the
removed DNS flags, and ignores the removed DNS environment variables.

## Verification

- Run the [endpoint tests](../../../rust/telepathy-core/src/engine/runtime/endpoint/tests.rs)
  with `rtk cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core -E 'test(runtime::endpoint::tests)'`.
- Run `system-tests/tests/sessions/test_peer_lookup.py` with the
  [local system tests](../../SYSTEM-TESTS.md). It captures the packets of a CLI that looks
  up a contact, also with the PKARR server unavailable.
- For a device capture, use fresh test profiles. Start capturing before launch,
  connect to a saved contact, and join a Room with a different member. Confirm
  that the clients actually resolved those peers. Repeat with the discovery
  server unavailable and fresh IDs to avoid cached results.
- Check for the raw public keys, hex IDs and z-base-32 IDs in plaintext,
  including DNS questions. DNS queries for server names are expected.
  The system tests intentionally use private HTTP servers, so their traffic cannot
  demonstrate HTTPS confidentiality.
