# Telepathy CLI Protocol

This document is the complete wire-protocol reference for `telepathy-cli`.
It covers startup configuration, input commands, and output lines (`ack`, `result`, `event`).

`telepathy-cli` reads newline-delimited JSON from `stdin` and writes newline-delimited JSON to `stdout`.
Each line is a complete JSON object.

## Startup

Startup networking configuration can be provided in two ways:

- CLI flags: `--listen-port <port>`, one or more `--bind-address <ip-address>` flags, and optional discovery flags `--relay-url` and `--pkarr-relay`
- Environment variables: `TELEPATHY_LISTEN_PORT`, `TELEPATHY_BIND_ADDRESSES`, `TELEPATHY_RELAY_URL`, and `TELEPATHY_PKARR_RELAY`

`--listen-port` / `TELEPATHY_LISTEN_PORT` must be a port number from `0` to `65535`. Invalid values are startup failures; if neither a flag nor `TELEPATHY_LISTEN_PORT` is set, the listen port defaults to `0`. `--bind-address` accepts one IP address per flag. `TELEPATHY_BIND_ADDRESSES` accepts a comma-separated list of IP addresses.

`--relay-url` / `TELEPATHY_RELAY_URL` sets the iroh relay URL. The relay must run iroh-relay 1.6.0 or later and list that URL in its `relay_urls`. `--pkarr-relay` / `TELEPATHY_PKARR_RELAY` sets the PKARR server used to publish and look up peer addresses. Omit either setting to use its default.

The CLI looks up no peers over DNS. The removed flags `--dns-endpoint` and `--dns-origin-domain` fail at startup with `unknown argument`. `TELEPATHY_DNS_ENDPOINT` and `TELEPATHY_DNS_ORIGIN_DOMAIN` are ignored without a message.

Both URLs require HTTPS. HTTP is allowed only for `localhost`, loopback IP addresses, private IPv4 addresses (RFC 1918) and unique local IPv6 addresses. For example, a local test can use `http://10.0.10.1:3340` and `http://10.0.10.1:8080/pkarr`.

`--worker-threads <n>` / `TELEPATHY_CLI_WORKER_THREADS` sets the number of tokio runtime worker threads. It must be a positive integer and defaults to `2`; invalid values are startup failures. The runtime's blocking pool is capped at 16 threads on top of the workers. System tests run dozens of CLIs in one container, so the CLI keeps a small fixed set of threads instead of a worker per core: an idle CLI runs 4 to 5 threads (main, the stdin reader, two workers and a transient blocking thread). The core opens and closes audio devices on one more thread, which lives while such a call runs. A stalled audio host call (`audio_input_sample_rate`, `audio_input_open`) parks that thread and no worker, so the runtime keeps running commands even with one worker.

Ordinary startup uses the Cpal audio host. `--system-test-audio` is a test-only option for the
system-test harness; it substitutes the basic mock input and output for physical audio.
`--capture-audio-frame-indices` instead selects the CLI-local sequenced input and capture output
used by the audio ordering system test. Its host lists one input and one output device, `mock`,
and opens no other, so an audio test or a call with another device fails with
`input device not found` or `output device not found`. The basic mock opens any device.

Precedence:

- If both flags and env vars are provided, flags win.

Startup failure behavior:

- On startup failure, the process writes a single `error` event to `stdout` and exits.

## Input Format

Input is an envelope with a flattened command:

```json
{"id":"<string>","cmd":"<snake_case_variant>","args":{...}}
```

For unit variants, `args` may be `{}` or may be omitted.

### Commands

| `cmd` | `args` fields |
|---|---|
| `set_identity` | `key_b64: string` (standard base64 of the raw key bytes), `blocked?: [string]` (peer IDs this identity has blocked, default none; replaces the previous identity's list) |
| `add_contact` | `id: string`, `nickname: string`, `peer_id: string`. The same `id` again updates the contact. A second `id` for a peer that already has one is refused |
| `remove_contact` | `id: string`. Deletes the contact as the app does, which ends its session. A peer that is not a contact is refused when it dials |
| `block_peer` | `peer_id: string`. Blocks the peer as the app does. Deletes its contact, ends its session and any call or room it is in, and refuses it until `unblock_peer` |
| `unblock_peer` | `peer_id: string`. The peer can be added as a contact again |
| `start_manager` | _(none)_ |
| `restart_manager` | _(none)_ |
| `shutdown` | _(none)_ |
| `start_session` | `contact_id: string` |
| `stop_session` | `contact_id: string` |
| `start_call` | `contact_id: string` |
| `end_call` | _(none)_ |
| `accept_call` | `request_id: string`, `accept: bool` |
| `join_room` | `members: [string]` (array of peer ID strings), `wait?: bool` (default `true`; `false` acks on dispatch and reports the outcome as a `join_room_result` event) |
| `send_chat` | `contact_id: string`, `text: string`, `attachments: [{name: string, data_b64: string}]` |
| `audio_test` | _(none; acks on dispatch and reports the outcome as an `audio_test_result` event)_ |
| `set_muted` | `value: bool` |
| `set_deafened` | `value: bool` |
| `set_input_volume_db` | `value: f32` (a number beyond the range of a 32-bit float is refused) |
| `set_output_volume_db` | `value: f32` (a number beyond the range of a 32-bit float is refused) |
| `set_rms_threshold_db` | `value: f32` (a number beyond the range of a 32-bit float is refused). 0 dB is one step of a 16-bit sample, and full scale is about 90 dB. Frames below the threshold are dropped once 40 in a row were below it |
| `set_denoise` | `value: bool` (updates the active microphone) |
| `set_codec_config` | `enabled: bool`, `vbr: bool`, `residual_bits: f32` (clamped to 2–8). Direct calls use compression if either side enables it and use the lower residual bit count. Rooms use a fixed codec |
| `set_efficiency_mode` | `value: bool` |
| `set_play_custom_ringtones` | `value: bool` |
| `set_custom_ringtone` | `data_b64: string \| null` (standard base64 of the SEA file sent with each call, or `null` to send none. A contact that plays custom ringtones gets it in its `accept_call_prompt`) |
| `set_input_device` | `id: string \| null` (`null` selects the default). A failed switch during a call returns an error and keeps the current input |
| `set_output_device` | `id: string \| null` (`null` selects the default). A failed switch during a call returns an error and keeps the current output |
| `drain_audio_frame_indices` | _(none; system-test audio capture only)_ |
| `list_devices` | _(none)_ |
| `stall_callback` | `kind: string`, `contact_id?: string` (see [Frontend stalls](#frontend-stalls)) |
| `release_callback` | `kind: string` |
| `crash_accept_prompt` | `contact_id?: string` (the next accept prompt for that contact, or any contact, crashes; see [Frontend stalls](#frontend-stalls)) |
| `cancel_join` | `request_id?: string` (aborts the `join_room` sent with `wait: false` whose command `id` matches, or every one in flight with an empty `args` object; error ack if none) |

Commands run one at a time in arrival order, except `stall_callback`,
`release_callback` and `crash_accept_prompt`, which are answered as soon as
they are read, even while another command (for example a blocked
`restart_manager`) is still running.
A `join_room` dispatched with `wait: false` and an `audio_test` each hold a read
lock on the client for the duration of the operation. A later `start_manager`
waits for them. Use `end_call` to stop a running audio test.

### Frontend stalls

System tests use stalls to model a frozen UI or a slow audio device. While a
stall is armed, every matching call parks until `release_callback` for that
kind, and each parked call emits a `callback_stalled` event. Nothing is stalled
unless a stall is armed. When stdin closes, all stalls are released; an
explicit `shutdown` keeps them armed so it can be checked against a stalled
frontend.

| `kind` | Parks | `contact_id` |
|---|---|---|
| `manager_stopped` | the `manager_active(Stopped)` event | not allowed |
| `session_connecting` | the `session_status(Connecting)` event | optional filter |
| `audio_input_sample_rate` | the audio host's input format query (call and room setup) | not allowed |
| `audio_input_open` | the audio host's input open (call and room controller setup) | not allowed |
| `call_ended` | the terminal `call_state` `CallEnded` event; every other call state is delivered at once | not allowed |
| `statistics` | the `statistics` event | not allowed |
| `message_received` | the `message_received` event | not allowed |

A parked callback is delivered when it is released, so its own event (for
example `manager_active`) appears after the release.

`crash_accept_prompt` arms a one-shot fault: the next matching accept-prompt
event emits `callback_crashed` and fails. A frontend that cannot show a prompt
fails the handler, so the core declines the offer at once instead of waiting
for its deadline. Declining through `accept_call` is different: the core
treats that as a normal decline.

`cancel_join` drops the join future the way a cancelled or timed-out caller
would. A join that waits for a parked audio host call is dropped at once. The
call goes on until it is released, and what it opened is closed again. No
`join_room_result` is emitted for the join.

## Output Format

Output lines are tagged objects:

- `{"kind":"ack", ...}`
- `{"kind":"result", ...}`
- `{"kind":"event", ...}`

### Ack / Result

Acknowledgements and results:

```json
{"kind":"ack","id":"<string>","ok":true}
{"kind":"ack","id":"<string>","ok":false,"error":"<string>"}
{"kind":"result","id":"<string>","data":{...}}
```

Notes:

- `error` is omitted on successful `ack` lines.
- `id` is the request id from the input envelope.
- Most commands emit an `ack` line.
- A valid JSON line with a string `id` that fails command validation receives
  a failed `ack` carrying that id.
- `list_devices` emits only a `result` line (no `ack`).
- `drain_audio_frame_indices` emits a `result` when audio frame capture is enabled; otherwise it
  emits a failed `ack` explaining that `--capture-audio-frame-indices` is required. Basic mock
  audio selected by `--system-test-audio` does not enable capture.

`list_devices` returns:

```json
{"kind":"result","id":"<string>","data":{"supported":false,"reason":"<string>"}}
```

`drain_audio_frame_indices` is a test-only command used with `--capture-audio-frame-indices`. It
atomically returns and clears up to 512 frame indices decoded from played samples and the IDs
of the devices that played them. The built-in microphone uses positive indices and the USB
microphone uses negative indices. Each frame also reports the mean absolute sample error
against the repeating 480-sample `probe` microphone signal, in signed 16-bit PCM units.
Use the built-in speaker at unity gain with noise suppression off to measure codec distortion.

```json
{"kind":"result","id":"<string>","data":{"indices":[1,2,-4],"output_device_ids":["mock","mock","usb"],"probe_errors":[8190,8191,8250]}}
```

### Events

Event lines flatten event payload fields into the top-level object:

```json
{"kind":"event","type":"<snake_case>", ...fields}
```

#### `ready`

Emitted once at startup:

```json
{"kind":"event","type":"ready","version":"<semver string>"}
```

#### `manager_active`

Emitted when the network manager changes state.
The payload is an externally tagged enum: exactly one of `Stopped`, `Starting`, `Active`, or `Failed` is present with value `null`.

Typical sequence after `start_manager`:

```json
{"kind":"event","type":"manager_active","Starting":null}
{"kind":"event","type":"manager_active","Active":null}
```

All variants:

```json
{"kind":"event","type":"manager_active","Stopped":null}
{"kind":"event","type":"manager_active","Starting":null}
{"kind":"event","type":"manager_active","Active":null}
{"kind":"event","type":"manager_active","Failed":null}
```

`Active` means the iroh endpoint is online (relay reachable). Wait for this state before starting sessions or calls.

`restart_manager` before `start_manager` returns an error ack immediately.
After startup, a command's wait for runtime readiness is capped at 30 seconds.
An elapsed readiness wait returns an error indicating the session manager has
yet to apply the runtime configuration.

#### `session_status`

Emitted when a peer's connection state changes.
The core gets its answer only once this line is written, and until then it keeps only
the latest later status of that peer. A reader that falls behind gets fewer statuses
instead of a growing queue.
`peer` is the contact's peer ID string.
`status` values:

```json
{"kind":"event","type":"session_status","peer":"<peer-id>","status":"Connecting"}
{"kind":"event","type":"session_status","peer":"<peer-id>","status":"Inactive"}
{"kind":"event","type":"session_status","peer":"<peer-id>","status":"Unknown"}
{"kind":"event","type":"session_status","peer":"<peer-id>","status":{"Connected":{"relayed":true,"remote_address":"1.2.3.4:5000"}}}
```

#### `call_state`

Emitted when call state changes.
The core gets its answer only once this line is written, and until then it keeps only
the latest later `Connected` of a room and `RoomJoin` or `RoomLeave` of a member.
`call_id` names the call or room the state belongs to. An accepted offer keeps the
number its `accept_call_prompt` carried as `request_id`.
`state` values:

```json
{"kind":"event","type":"call_state","call_id":3,"state":"Connected"}
{"kind":"event","type":"call_state","call_id":3,"state":"Waiting"}
{"kind":"event","type":"call_state","call_id":3,"state":{"RoomJoin":"<peer-id>"}}
{"kind":"event","type":"call_state","call_id":3,"state":{"RoomLeave":"<peer-id>"}}
{"kind":"event","type":"call_state","call_id":3,"state":{"CallEnded":["<reason-string>",<was_error:bool>]}}
```

#### `statistics`

Emitted periodically during a call. The next sample is taken from the core only
once this line is written, so a reader that falls behind gets fewer samples
instead of a growing queue.
Latencies are in milliseconds and bandwidths in bytes. In a room, `members` lists
the connected members with the traffic since the client joined, `latency` is the
highest of theirs, and the bandwidths also count members who have left. A
member's `latency` is `null` until it is measured. `members` is empty in a direct
call:

```json
{"kind":"event","type":"statistics","input_level":0.0,"output_level":0.0,"latency":48,"upload_bandwidth":52000,"download_bandwidth":51000,"loss":0,"members":[{"peer_id":"…","latency":48,"upload_bandwidth":52000,"download_bandwidth":51000}]}
```

#### `message_received`

Emitted when a chat message arrives. The next message is taken from the core only
once this line is written, so a reader that falls behind can see a later event of
another type first, and messages still waiting at shutdown are not printed.
`peer` is the peer ID string of the contact who sent it.
`time` is the time shown beside the message, as the app formats it.
`attachments` entries include `name` and raw byte array `data` (not base64):

```json
{"kind":"event","type":"message_received","call_id":3,"text":"hello","peer":"<peer-id>","time":" 9:41 AM","attachments":[{"name":"file.txt","data":[104,101,108,108,111]}]}
```

#### `video_lifecycle`

Each event identifies a video attempt by its peer ID and 16-byte session ID.
`role` describes the local peer (`Sender` or `Receiver`). A share enters
`Active` when media startup succeeds. Its `Terminal` event includes the reason it ended.
The next video event is taken from the core only once this line is written.

```json
{"kind":"event","type":"video_lifecycle","event":{"identity":{"peer_id":"d8f8e38461a0f93fa52ea93ad61734b64b8c7b94348d3044162f63c48a8c1d11","session_id":[15,12,98,46,92,187,72,6,157,99,114,113,212,7,129,50]},"role":"Sender","source":"Display","phase":"Active","terminal_reason":null}}
{"kind":"event","type":"video_lifecycle","event":{"identity":{"peer_id":"d8f8e38461a0f93fa52ea93ad61734b64b8c7b94348d3044162f63c48a8c1d11","session_id":[15,12,98,46,92,187,72,6,157,99,114,113,212,7,129,50]},"role":"Sender","source":"Display","phase":"Terminal","terminal_reason":"Stopped"}}
```

#### `accept_call_prompt`

Emitted when an incoming call arrives and user confirmation is required.
The core gets its answer only once this line is written. While three prompts wait for
that, it holds the next one back and drops it if the caller gives up first.
`has_ringtone` is true when the caller sent a ringtone and `set_play_custom_ringtones` is on.
Respond with `accept_call` and the provided `request_id`:

```json
{"kind":"event","type":"accept_call_prompt","request_id":"<uuid>","contact_id":"<string>","has_ringtone":false}
```

#### `accept_call_canceled`

Emitted if the caller hangs up before the prompt is answered:

```json
{"kind":"event","type":"accept_call_canceled","request_id":"<uuid>"}
```

#### `callback_stalled`

Emitted when a frontend event or audio host call parks on an armed stall:

```json
{"kind":"event","type":"callback_stalled","callback":"session_connecting","contact_id":"bob"}
```

#### `callback_crashed`

Emitted right before the accept-prompt event fails on request
(`crash_accept_prompt`):

```json
{"kind":"event","type":"callback_crashed","callback":"accept_call","contact_id":"alice"}
```

#### `join_room_result`

Emitted when a `join_room` sent with `wait: false` finishes. `request_id` is
the command's `id`; `error` is present only when `ok` is `false`:

```json
{"kind":"event","type":"join_room_result","request_id":"7","ok":false,"error":"A call is already active"}
```

#### `audio_test_result`

`audio_test` acknowledges dispatch before starting the loopback in the
background. The completion event carries the command's `id` as `request_id`
and includes `error` when `ok` is `false`. An audio test still in progress
when the CLI exits is aborted and may have no completion event.

```json
{"kind":"event","type":"audio_test_result","request_id":"audio-1","ok":true}
{"kind":"event","type":"audio_test_result","request_id":"audio-2","ok":false,"error":"A call is already active"}
```

#### `error`

Emitted for invalid JSON, lines that are not valid UTF-8, lines longer than
16 MiB, invalid envelopes without a string request id, stdin errors, and
startup failures. These events carry `id: null`. The CLI keeps reading commands
after a line it refused. A stdin error ends the input, as closing stdin does.

```json
{"kind":"event","type":"error","id":null,"message":"<string>"}
```

## Lifecycle

Expected high-level interaction:

1. Host starts `telepathy-cli`.
2. CLI initializes and emits `ready`.
3. Host sends commands with unique `id` values.
4. CLI emits an `ack` for most requests; `list_devices` and enabled test-audio capture emit `result`.
5. CLI emits asynchronous `event` lines at any time.
6. On fatal startup failure, CLI emits one `error` event and exits.

SIGINT interrupts command execution, including an in-progress `shutdown`. The CLI
then releases every stall and shuts the manager down before exiting, so peers get a
goodbye; that includes a shutdown SIGINT interrupted, which the core's cancel-safe
`shutdown()` resumes. A second SIGINT exits without waiting for it.
An interrupted command may have no reply.

Before exiting, the CLI waits until its reader has taken every line. A SIGINT during
that wait, or a second SIGINT, ends it with status 1 and drops the lines that were not
written.

When a write to stdout fails, for example because its reader closed the pipe, the
CLI stops reading commands, shuts the manager down as it does for SIGINT and exits
with status 1. Lines that were not written are dropped.

```mermaid
sequenceDiagram
    participant Host
    participant CLI as telepathy-cli

    Host->>CLI: start process
    CLI-->>Host: {"kind":"event","type":"ready",...}

    Host->>CLI: {"id":"1","cmd":"start_manager","args":{}}
    CLI-->>Host: {"kind":"ack","id":"1","ok":true}
    CLI-->>Host: {"kind":"event","type":"manager_active","Starting":null}
    CLI-->>Host: {"kind":"event","type":"manager_active","Active":null}

    Host->>CLI: {"id":"2","cmd":"list_devices","args":{}}
    CLI-->>Host: {"kind":"result","id":"2","data":{...}}

    CLI-->>Host: {"kind":"event","type":"session_status",...}
    CLI-->>Host: {"kind":"event","type":"call_state",...}
```

## Attachments Encoding Asymmetry

Attachments use different encodings for input and output:

- In `send_chat` input, attachment bytes are provided as base64 string `data_b64`.
- In `message_received` output, attachment bytes are serialized as raw JSON byte array `data` (`[u8]`).

Consumers should implement both paths explicitly:

- Encode bytes to base64 for `send_chat`.
- Decode raw numeric arrays for `message_received`.
