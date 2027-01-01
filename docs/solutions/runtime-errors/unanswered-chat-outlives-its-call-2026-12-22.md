---
title: Chat the Frontend Never Took Outlived Its Call
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-core frontend events
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "Up to 32 MiB of chat stays in memory after a call ends for an unresponsive frontend"
  - "The CLI's output queue grows without limit when nobody reads stdout"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/frontend_events/mod.rs
  - rust/telepathy-cli/src/frontend/hub.rs
tags: [chat, backpressure, backlog, cli]
---

# Chat the Frontend Never Took Outlived Its Call

Findings: [SEC-045](../../findings/2026-12-19-security-audit/SEC-045-cli-stdout-backpressure-bypasses-the-core-chat-b.md),
[SEC-049](../../findings/2026-12-19-security-audit/SEC-049-unanswered-chat-deliveries-survive-call-teardown.md).

## Problem

A call ends when the frontend stops answering chat, but its messages stayed in memory until the
frontend answered. The CLI answered before its output was read, so the limit never applied there.

## Solution

- A delivery is cancelled by the token that ends the call for an unresponsive frontend.
- Do not cancel when the call ends for another reason. A peer can send its last message and hang
  up at once, and the call is over before the frontend is given that message.
- The CLI holds one permit per chat message until the line is written. Acknowledgements and other
  events do not wait for it.
