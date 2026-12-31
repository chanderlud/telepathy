---
title: Pin the Wire Format as Literal Bytes
date: 2026-12-25
category: docs/solutions/conventions/
module: telepathy-core session protocol
problem_type: convention
component: testing_framework
severity: medium
applies_when:
  - "Changing a session message or a type inside one"
  - "Sharing message types between the core and a test"
tags: [protocol, speedy, compatibility, testing]
---

# Pin the Wire Format as Literal Bytes

Finding: TEST-06 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

A test that encodes and decodes with the same code passes for any layout. Swapping two fields
of a message kept every such test green while breaking calls with other versions of the app.

The tests in `rust/telepathy-core/src/engine/session/messages/mod.rs` compare every session message, and
every type inside one, with bytes written out by hand. They also decode those bytes and check
the fields.

- When one of them fails, the change breaks calls with released versions. Keep the old layout,
  or change the session ALPN on purpose and update the bytes.
- Add bytes for every new message or field. Write them from the format, and never copy them
  from the output of the encoder under test.
- Keep the hand-written frames for the newer video envelope, the old protocol version and
  malformed input. The current types cannot express them.
