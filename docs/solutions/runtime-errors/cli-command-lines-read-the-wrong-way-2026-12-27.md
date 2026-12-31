---
title: Read a CLI Command Line Without Trusting Its Shape
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: telepathy-cli
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A command written as docs/CLI.md shows it gets a failed ack"
  - "The CLI exits with status 0 after one line that is not UTF-8"
  - "A line without an ending grows the CLI's memory without a bound"
  - "A volume of 1e39 is acknowledged and every peer volume becomes NaN"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-cli/src/protocol/input/mod.rs
  - rust/telepathy-cli/src/protocol/commands.rs
  - rust/telepathy-cli/src/runner/dispatcher.rs
tags: [cli, ndjson, stdin, serde, input-validation]
---

# Read a CLI Command Line Without Trusting Its Shape

Findings MS-TOOLING-01, 02, 03, 05, 21 and 32 in the
[tooling record](../../findings/2026-12-27-mutation-stress-campaign/tooling.md).

## Solution

- Read stdin as bytes, one line at a time, with a length limit
  (`input::read_line`). `BufRead::lines` fails the whole stream on a byte that is not
  UTF-8 and keeps a line of any length in memory. A refused line gets an `error` event
  and the reader goes on with the next one. A real read error still ends the input.
- The limit is 16 MiB. The core sends a chat of up to 8 MiB, and base64 makes its
  `send_chat` line a third longer.
- The line ending does not count towards the limit. The carriage return of CRLF arrives
  before the reader knows that the line ends, so it allows one byte more while reading and
  checks the limit after it removed the ending.
- Serde reads a command without arguments as a unit variant, which refuses an `args`
  object. `Envelope::from_json` retries without the object when it is empty, so that both
  forms that `docs/CLI.md` allows work.
- Serde reads a JSON number beyond the range of `f32` as infinity. The three level
  commands deserialize through `finite_f32`.
- A flag replaces the value of its environment variable. `--bind-address` used to add to
  `TELEPATHY_BIND_ADDRESSES`.

## Pitfall

The core does not check a level either. `set_output_volume` adds the difference to the old
level to every peer volume, so one infinite value followed by a finite one leaves NaN. The
app's sliders cannot send such a value. The CLI could.
