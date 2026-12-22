---
title: A Profile's Stored Peer ID Could Belong to Another Key
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: Flutter profiles
problem_type: runtime_error
component: frontend_stimulus
severity: low
symptoms:
  - "A profile is shown and shared with a peer ID that its key does not own"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - lib/controllers/profiles_controller.dart
tags: [flutter, profiles, identity, secure-storage]
---

# A Profile's Stored Peer ID Could Belong to Another Key

Finding: [SEC-027](../../findings/2026-12-19-security-audit/SEC-027-stored-profile-peer-id-is-loaded-without-being-b.md).

## Problem

A profile stored its peer ID beside its key and nothing checked that they belong together.

## Solution

Loading derives the ID with `peer_id_from_key` and ignores the stored one. Rejecting a mismatch would drop the profile from the index and lose an identity whose key is intact. The ID is still written, because older versions skip a profile without one.

## Tests

`test/controllers/profiles_controller_test.dart`.
