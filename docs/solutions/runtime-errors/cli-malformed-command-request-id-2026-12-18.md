---
title: Preserve the Request ID When Rejecting a CLI Command
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-cli
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A malformed command produces an error event while its sender waits for an ack"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-cli/src/runner/dispatcher.rs
  - system-tests/harness/process.py
tags: [cli, ndjson, request-id, deserialization]
---

# Preserve the Request ID When Rejecting a CLI Command

Deserializing a line directly into `Envelope` discards the request id if any
command argument has the wrong shape. The sender waiting for that id cannot
correlate the error event.

Parse JSON into `serde_json::Value` and extract the string id before
deserializing the envelope. Use the extracted id for a failed ack when
validation fails. An invalid line without a usable id receives a protocol
error event.

`race_audit_cli_2_malformed_command_is_never_answered_by_id` covers missing
fields, a mistyped argument, and an unknown command.
`test_race_audit_scenario_malformed_command_is_answered_by_id` checks that the
scenario runner receives a failed ack.
