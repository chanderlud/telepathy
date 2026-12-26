---
title: The Web CSP Blocked the Audio Worklet and Worker Threads, So Browser Calls Failed
date: 2026-12-19
category: docs/solutions/runtime-errors/
module: web deployment headers
problem_type: runtime_error
component: configuration
severity: critical
symptoms:
  - "Starting a call in the browser shows 'Call failed: Audio error: ... AbortError: Unable to load a worklet's module'"
  - "With the worklet allowed, the call stays at 'Connecting' and the console shows 'RuntimeError: unreachable' in wasm_thread::wasm32::utils::is_web_worker_thread"
root_cause: config_error
resolution_type: config_change
related_components:
  - web/_headers
  - rust/telepathy-audio/src/platform/web_audio.rs
tags: [wasm, csp, audio-worklet, wasm-thread, cloudflare-pages]
---

# The Web CSP Blocked the Audio Worklet and Worker Threads, So Browser Calls Failed

## Problem

The Content-Security-Policy added to `web/_headers` on 2026-11-29 allowed
scripts only from `'self'` plus `'wasm-unsafe-eval'`. The app started, and
the web smoke check passed, but every call failed:

- `WebAudioWrapper` registers its AudioWorklet processor from a `blob:` URL.
  `audioWorklet.addModule` is governed by `script-src`, so Chromium refused
  the module and the microphone never opened.
- telepathy-audio starts its input and playback threads with `wasm_thread`,
  which calls `js_sys::eval("self")` to tell a worker from the main thread and
  unwraps the result. Without `'unsafe-eval'` the eval throws, the unwrap
  panics, and the wasm module aborts.

## Solution

`script-src` now also allows `'unsafe-eval'` and `blob:`. Both are what the
audio stack needs as written; removing `'unsafe-eval'` again requires
replacing `wasm_thread`'s eval (a fork or another thread crate), and removing
`blob:` requires serving the worklet processor as a static file.

`script-src` also allows `https://static.cloudflareinsights.com`, the host of
the script Cloudflare Web Analytics adds to the official web app. The script
loads under `Cross-Origin-Embedder-Policy: require-corp` because Cloudflare's
tag requests it with `crossorigin="anonymous"`.

`_headers` is parsed by `.github/scripts/smoke_web.py` and
`system-tests/browser/conftest.py`, which both expect one `/*` rule with
indented header lines, so it cannot hold comments; this note is the record of
why each source is there.

## Verification

`system-tests/browser` serves the web build with these headers (adding only
the local relay and PKARR origins to `connect-src`) and places real calls.
With the old `script-src`, the browser-to-CLI test failed with the worklet
error; with the worklet allowed but no `'unsafe-eval'`, it stalled at
Connecting with the `wasm_thread` panic. With both, all three tests pass.
