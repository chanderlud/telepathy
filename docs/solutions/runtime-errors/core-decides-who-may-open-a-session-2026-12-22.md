---
title: The Frontend Decided Who May Open a Session
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-core admission
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A contact of the next profile is admitted on the current identity while a switch is prepared"
  - "Strangers' connections stay open while the frontend is busy"
  - "A renamed contact keeps its old name in call messages until its session ends"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/runtime/intent.rs
  - rust/telepathy-core/src/internal/runtime/manager/iteration.rs
  - rust/telepathy-core/src/internal/session/connect.rs
  - lib/controllers/profiles_controller.dart
tags: [admission, contacts, identity-switch, callbacks, handshake, frontend]
---

# The Frontend Decided Who May Open a Session

Findings: [SEC-032](../../findings/2026-12-19-security-audit/SEC-032-unbounded-workers-accumulate-before-incoming-pee.md),
[SEC-050](../../findings/2026-12-19-security-audit/SEC-050-target-profile-contacts-are-admitted-on-the-orig.md).

## Problem

Every incoming connection asked the frontend for its contact twice, through a callback
serialized behind a mutex. The answer came from whichever profile the app was showing,
could take forever, and disagreed with the contact list the runtime already kept.

## Solution

The runtime's own contact list decides. The frontend passes its contacts with the identity
in `set_identity`, and `update_contact` after each addition or change. The callback is gone.

- A worker takes the peer's scope first and looks the contact up second. A removal or an
  identity switch after that cancels the scope, and the directory refuses the session.
- `update_contact` admits a contact without dialing it, and cannot fail. A contact whose
  `start_session` failed is still let in.
- `ProfilesController.saveContact` saves and updates in the queue that also runs profile
  switches, so a contact cannot reach the wrong identity.
- At most 64 connections are in their handshake, for five seconds each. Later ones wait in the
  transport. Refusing them would let strangers with stalled handshakes shut contacts out.
- A peer is looked up before iroh registers its connection, because registering sends the peer this
  device's addresses. It is looked up again afterwards, because the contacts can change in between.

## Limit

Strangers that keep sending connection attempts can still hold all 64 places, because an address is not
checked before it takes one. `Incoming::retry` cannot be used for that check. Until iroh has chosen a path it
sends each handshake packet to every known address of the peer, and noq closes a connection whose retry token
arrives from another address than the one it was issued for (`IncomingToken::from_header`, noq-proto 1.6.0).
A trial with retries refused one of 60 dials from a contact on three networks.

## Prevention

- Do not add callbacks that return a decision. Give the core the data and let it decide.
- Do not await an incoming `Accepting` directly. That registers the connection before anyone has
  checked the peer. `Sessions::admit_incoming` checks first. The admission tests count the
  `ADD_ADDRESS` frames a refused peer receives, because `Endpoint::remote_info` does not show them.
- Tests that froze a worker inside the lookup now use a scripted peer, or a UDP route that
  withholds replies (`StalledRoute` in `session/admission.rs`).
