---
title: A Discovery Server That Hangs, Redirects or Names a Plain Relay
date: 2026-12-30
category: docs/solutions/runtime-errors/
module: telepathy-core endpoint setup
problem_type: runtime_error
component: networking
severity: medium
symptoms:
  - "A contact shows as connecting until the app restarts, although the discovery server works again"
  - "Contacts cannot find the app after the discovery server was silent once"
  - "A network capture shows Peer IDs in plain HTTP requests or relay frames"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/runtime/endpoint/discovery/mod.rs
  - rust/telepathy-core/src/engine/runtime/endpoint/mod.rs
  - rust/telepathy-core/src/types/network.rs
tags: [iroh, pkarr, discovery, relay, privacy, timeout, redirect, resource-limit]
---

# A Discovery Server That Hangs, Redirects or Names a Plain Relay

Findings: MS-ROOMS-30 to MS-ROOMS-36 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/rooms.md#contact-lookups-over-https-220).

## Problem

iroh's PKARR client trusts its server. It waits without a limit, reads an answer of any size and follows up
to ten redirects, also from HTTPS to HTTP. iroh runs one lookup for each contact and lets later dials wait
for it, so one request without an answer blocks the contact. Its publisher waits in the same way and then
sends no new address.

A record can name any relay, and iroh connects to it. The relays in the settings are not a list of allowed
ones.

## Solution

`discovery.rs` publishes and looks up the same signed records with its own HTTP client. A request ends after
ten seconds, HTTPS never leads to HTTP, and reading stops at the size of the largest record. Relays that
`check_server_url` refuses are left out of what a lookup returns.

The browser build still uses iroh's client.

## Pitfalls

- `https_only` of reqwest also covers redirects. A redirect policy alone has to look at each step.
- `error_for_status` takes a redirect that was not followed for a success. For a PUT, that would count as
  published.
- An error of reqwest contains the URL, and here the URL contains a Peer ID. `without_url` keeps it out of
  the log.
- The records of the released versions hold a relay and no direct address. A contact whose only relay is left
  out has to dial the app.

## Tests

The tests in `runtime/endpoint/discovery/tests.rs`, and
`runtime::network_settings::contacts_are_looked_up_on_a_new_server_while_the_old_one_does_not_answer`.
