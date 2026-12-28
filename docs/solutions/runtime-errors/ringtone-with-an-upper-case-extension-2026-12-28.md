---
title: A Ringtone Named RING.WAV Was Refused
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core ringtones
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "Choosing a WAV file with an upper-case extension reports an unsupported file type"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/player.rs
tags: [ringtone, wav, windows, file-picker]
---

# A Ringtone Named RING.WAV Was Refused

Finding: [MS-VIDEO-08](../../findings/2026-12-27-mutation-stress-campaign/video.md).

The file picker on Windows ignores case when it filters for `wav`, so it offers `RING.WAV`.
`load_ringtone` compared the extension exactly and refused the file. It ignores case now.

`a_ringtone_can_have_an_upper_case_extension` in `player.rs` covers it.
