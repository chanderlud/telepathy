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

Start with the empty preset in [endpoint setup](../../../rust/telepathy-core/src/internal/runtime/endpoint.rs).
Use the same PKARR server for publication and resolution. Older clients already
publish signed packets there, so they remain discoverable without a DNS fallback.
A self-hosted server must handle both PUT and GET at the configured path.

Native builds use [a client of their own](../../../rust/telepathy-core/src/internal/runtime/endpoint/discovery.rs)
for this. iroh's follows a redirect to HTTP and connects to a plain HTTP relay that a contact names, and both
show Peer IDs. See [the write-up](../runtime-errors/discovery-server-that-hangs-or-redirects-2026-12-30.md).

## Verification

- Run the [endpoint tests](../../../rust/telepathy-core/src/internal/runtime/endpoint/tests.rs)
  with `rtk cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core -E 'test(runtime::endpoint::tests)'`.
- For a device capture, use fresh test profiles. Start capturing before launch,
  connect to a saved contact, and join a Room with a different member. Confirm
  that the clients actually resolved those peers. Repeat with the discovery
  server unavailable and fresh IDs to avoid cached results.
- Check for the raw public keys, hex IDs and z-base-32 IDs in plaintext,
  including DNS questions. DNS queries for server names are expected.
  The [local system tests](../../SYSTEM-TESTS.md) intentionally use private HTTP
  servers, so their traffic cannot demonstrate HTTPS confidentiality.
