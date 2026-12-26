# Frontend API audit (area prefix API)

Audited tree: `/home/coder/workspaces/telepathy-worktrees/backend-design-audit` at `614213e1` (branch `codex/backend-design-audit`). Nothing in that tree was edited, built or formatted. All claims below come from reading the source, `rg`, `codegraph explore`, `git log` and the documents under `docs/`. No test was executed, so every interleaving is derived from the code and is marked as such.

Paths are relative to the repository root. Rust paths under `rust/telepathy-core/src/` are shortened to `core/…`.

## 1. How the subsystem works now

**Shape.** Dart builds three shared, mutable, opaque configuration objects (`NetworkConfig`, `ScreenshareConfig`, `CodecConfig`), an `Overlay` and a `FlutterCallbacks` value holding seven Dart closures, then constructs one opaque `Telepathy` (`lib/main.dart:231-246`, `core/flutter.rs:60-79`). `Telepathy` wraps `TelepathyHandle<FlutterCallbacks, CpalAudioHost>` and exposes 35 methods, almost all of them one-line forwards (`core/flutter.rs:59-317`). `NativeTelepathy` repeats the same forwarding for Rust consumers (`core/native.rs:54-253`), and its only consumer is the CLI (`rust/telepathy-cli/src/runner.rs:15,25,95`). The integration tests call `TelepathyHandle` directly. The generated bridge exports 119 functions and 14 opaque types (`core/frb_generated.rs`, 9,900 lines).

**Requests.** Every Dart call is a method on `Telepathy`, on one of the config objects, on `Overlay`, on `SoundPlayer` or a free function. Results are `Result<(), DartError>` with a message string (`core/types.rs:932-935`). The exceptions are `NetworkConfigUpdateError` (field plus message) and the video outcome enums.

**Observations.** The core reaches the frontend through the `CoreCallbacks` trait (`core/internal/callbacks.rs:10-39`) over three separate delivery paths:

| Path | Carries | Owner and mechanism |
| --- | --- | --- |
| `FrontendEvents` dispatcher (`core/internal/frontend_events.rs:280-347`) | manager state, call state, session status, chat | One task per handle, spawned lazily by the first emission (`:194-204`). An unbounded mpsc feeds it. It calls the callback, polls the future once to keep invocation order, then parks the unfinished future in a `FuturesUnordered`. A per-peer map of cancellation tokens abandons superseded session statuses (`:285-308`). A per-call `ChatBacklog` (two atomics and a token, `:207-266`) ends the call when 100 messages or 32 MiB stay unanswered. |
| Video forwarder (`core/internal/video/call/mod.rs:40-52`) | `VideoLifecycleEvent` | One detached task per peer session. It awaits `callbacks.video_lifecycle` inline, one event at a time. |
| Statistics forwarder (`core/internal/media/statistics.rs:64-140`) | `Statistics` | One detached task per call reads a `watch` slot. `StatisticsPosts` (an atomic turn counter and a tokio mutex) keeps an older call from posting after a newer one. |

The accept prompt is a fourth path. `get_accept_handle` returns a `JoinHandle<bool>` and takes an `Arc<Notify>` for cancellation (`core/internal/callbacks.rs:25-30`). Each binding spawns a task per prompt (`core/flutter/callbacks.rs:36-53`, `core/native.rs:330-353`).

**Flutter binding of the callbacks.** Each Dart closure sits in `Arc<tokio::sync::Mutex<dyn Fn>>` (`core/flutter.rs:20`). `notify` locks that mutex and holds it across the Dart future (`core/flutter.rs:375-379`). The generated Dart wrapper awaits the Dart handler before it answers (`lib/core/rust/frb_generated.dart:3915-3945`, `rawOutput = Box(await raw(arg0))`). Each of the seven callbacks therefore has its own FIFO queue, and a slow Dart handler delays only later events of the same kind.

**Core waits on the frontend.** Two production waits remain. Endpoint setup waits for the answer to `ManagerState::Starting` (`core/internal/runtime/endpoint.rs:41-47`). A dial waits for the answer to `SessionStatus::Connecting` (`core/internal/session/connect.rs:286-296`). Both race a cancellation scope. The accept prompt waits for the boolean until the offer deadline (`core/internal/session/negotiation/incoming.rs:264-389`).

**State owners.**

| State | Rust owner | Dart copy | How the copy is kept |
| --- | --- | --- | --- |
| Call ownership and phase | `CallSlot` (std mutex, `Notify`, generation counter, `core/internal/call/slot.rs:16-66`) | `StateController`: `CallLifecycle`, attempt counter, pending and active contact and room, start operation, status string (`lib/controllers/state_controller.dart:15-37`) | Rebuilt from `CallState` edges, from the result of `startCall` and `joinRoom`, and from the user's own presses |
| Room members online | room controller | `Room.online` list on the persisted model (`lib/models/room.dart:15`) | `RoomJoin` and `RoomLeave` deltas (`state_controller.dart:311-319`) |
| Per-peer session status | directory | `StateController.sessions` map (`:40`) | Inserted on every status (`:326-329`), cleared when the manager leaves `Active` (`:295-301`) |
| Manager state | `ManagerHandle` | `_sessionManagerState` | Level event |
| Video sessions | `VideoSessions` per peer session | `_videoSessions` map (`:45`) | Per-session phase events with one terminal event (`:375-397`) |
| Contacts | `RuntimeIntent` desired contacts, `AudioControls` peer volumes | Opaque `Contact` handles in `Profile.contacts` plus JSON in secure storage | `set_identity`, `update_contact`, `stop_session`, `set_contact_output_volume`, `prepare_identity_switch` |
| Audio settings | `AudioControls` atomics and locks (`core/internal/media/controls.rs:21-83`) | `AudioSettingsController`, `PreferencesController` plus shared preferences | One setter call per field |
| Network, codec, screenshare settings | Fields of the shared opaque objects (`core/types.rs:376-401, 631-645, 786-801`) | Dart reads the values back through getters to persist them | Dart mutates the shared object while the core reads it |
| Mute and deafen | atomics in `AudioControls` | `_muted`, `_deafened` | Dart is the source and pushes both |
| Audio test running | `CallSlotState::AudioTest` plus a registration in `AudioControls` | `inAudioTest` flag around the `audioTest` future | Dart sets and clears it itself |

**Teardown.** `TelepathyHandle::shutdown` cancels the manager, cancels unpublished room joins, joins the manager and the room controllers, then calls `flush_invocations` so every queued observation has been handed to the callback (`core/internal.rs:436-448`). The dispatcher is never aborted. It ends when every `FrontendEvents` clone is dropped and every parked delivery is answered or cancelled (`frontend_events.rs:343-346`). Dart calls `shutdown` from the window close handler (`lib/app.dart:94-103`).

**Second consumer.** The CLI wraps the seven callbacks in closures that all send into one `Event` enum over one unbounded channel (`rust/telepathy-cli/src/callbacks.rs:42-169`, `events.rs:12-77`). It answers accept prompts by request id through a command (`runner.rs:493-508`). The CLI already converts the callback API into one ordered event stream with request and reply for the prompt.

## 2. Exported API and its Dart callers

Callers are in `lib/` outside `lib/core/rust/` and `lib/core/testing/`. "tests" means only `test/` uses it. **Unused** means no Dart caller anywhere.

### 2.1 `Telepathy` (`core/flutter.rs`)

| Export | Dart callers |
| --- | --- |
| `new` | `main.dart:240` |
| `start_manager` | `main.dart:256` |
| `set_identity` | `main.dart:250` |
| `prepare_identity_switch`, `PreparedIdentitySwitch.commit` | `controllers/profiles_controller.dart:481, 493` |
| `restart_manager` | `widgets/contacts/contacts_list.dart:147`, `screens/settings/sections/networking.dart:864` |
| `shutdown` | `app.dart:98` |
| `start_session` | `widgets/contacts/contact_widget.dart:267`, `widgets/contacts/add_entry_dialog.dart:282` |
| `stop_session` | `contact_widget.dart:111` |
| `update_contact` | `profiles_controller.dart:286` |
| `new_start_operation`, `StartOperation.cancel` | `contact_widget.dart:357`, `widgets/contacts/room_widget.dart:178`, `controllers/state_controller.dart:231` |
| `start_call` | `contact_widget.dart:367` |
| `join_room` | `room_widget.dart:188` |
| `end_call` | `core/utils/unseen_call.dart:22`, `audio_settings.dart:277`, `contact_widget.dart:319`, `room_widget.dart:140`, `widgets/call/room_details_widget.dart:81` |
| `audio_test` | `screens/settings/sections/audio_settings.dart:282` |
| `build_chat`, `send_chat` | `widgets/chat/chat_widget.dart:87, 94` |
| `request_video_source`, `stop_video_source`, `video_capabilities` | `widgets/call/call_controls.dart:71, 75, 67` |
| `set_rms_threshold`, `set_input_volume`, `set_output_volume` | `main.dart:265-267`, `call_controls.dart:326, 299, 272` |
| `set_contact_output_volume` | `contact_widget.dart:155` |
| `set_muted`, `set_deafened` | `call_controls.dart:372, 395-396` |
| `set_denoise`, `set_play_custom_ringtones`, `set_efficiency_mode` | `main.dart:268-276`, `audio_settings.dart:327, 336, 359, 413` |
| `set_custom_ringtone` | `controllers/preferences_controller.dart:52, 56, 71, 89` |
| `set_input_device`, `set_output_device` | `main.dart:271-274`, `audio_settings.dart:186, 228` |
| `set_model` | `core/utils/asset_loader.dart:18, 23` |
| `pause_statistics`, `resume_statistics` | `app.dart:107, 112, 117` |
| `list_devices` | `controllers/audio_devices_controller.dart:46` |

### 2.2 Callbacks (`FlutterCallbacks::new`, `main.dart:231-238`)

| Callback | Dart handler |
| --- | --- |
| `accept_call` | local closure `main.dart:120-160` |
| `call_state` | local closure `main.dart:163-229` |
| `session_status` | `StateController.updateSession` (`state_controller.dart:326`) |
| `statistics` | `StatisticsController.setStatistics` (`statistics_controller.dart:37`) |
| `message_received` | `ChatStateController.messageReceived` (`chat_controller.dart:133`) |
| `manager_active` | `StateController.setSessionManager` (`state_controller.dart:295`) |
| `video_lifecycle` | `StateController.videoLifecycle` (`state_controller.dart:375`) |

### 2.3 Types in `core/types.rs`, `core/lib.rs`

| Export | Dart callers |
| --- | --- |
| `Contact::new`, `from_parts` | `profiles_controller.dart:56, 562` |
| `Contact::id`, `nickname`, `peer_id`, `output_volume` | 33 call sites in 11 files |
| `Contact::set_nickname`, `set_output_volume` | `contact_widget.dart:141, 154` |
| `Contact::pub_clone` | `main.dart:253`, `profiles_controller.dart:479` |
| `Contact::get_peer_id` (generates the opaque `PublicKey` type) | **Unused** in Dart. The mock and the test fake have to implement it (`lib/core/testing/mock_backend.dart:59-60, 84-90`). Rust tests and the CLI call the Rust method. |
| `ChatMessage::attachments`, `clear_attachments` | `chat_controller.dart:134, 164`, `chat_widget.dart:96` |
| `ChatMessage::is_sender`, `time`, getter `text` | `chat_widget.dart:124`, `widgets/chat/message_item.dart:64, 26, 54` |
| `ChatMessage` getter `receiver`, setters `receiver` and `text` | **Unused**. Generated because the fields are `pub` (`types.rs:159, 161`). |
| `FrontendNotify::notified` | `main.dart:147` |
| `FrontendNotify::notify` | **Unused** (`types.rs:369-373`) |
| `NetworkConfig::new`, `update` | `controllers/network_settings_controller.dart:150, 112`, `networking.dart:792` |
| `NetworkConfig` six getters | `network_settings_controller.dart:161-193`, `networking.dart:94-121, 931-935` |
| `NetworkConfig::default`, `CodecConfig::default`, `Capabilities::default`, `Statistics::default` | **Unused** |
| `ScreenshareConfig::new`, `to_bytes`, `recording_config`, `capabilities`, `update_recording_config` | `network_settings_controller.dart:204, 211, 217`, `screens/settings/sections/screenshare_settings.dart:38, 40, 225` |
| `ScreenshareConfig::video_capabilities` | **Unused** in Dart. `Telepathy::video_capabilities` is called instead. |
| `ScreenshareConfig::default`, `Overlay::default` | tests (`test/core/frontend_callbacks_test.dart:46-47`) |
| `CodecConfig::new`, four setters, `to_values`, `vbr_effort`, `max_vbr_effort`, `recommended_vbr_effort` | `network_settings_controller.dart:222-263`, `audio_settings.dart:422-429` |
| `Capabilities::encoders`, `devices`, `RecordingConfig` five getters | `screenshare_settings.dart:54-140` |
| `AudioDevice` | `audio_devices_controller.dart`, `audio_settings.dart` |
| `SessionStatus::Unknown` | Rust never constructs it. Dart uses it as the default for a missing map entry (`state_controller.dart:332`). |
| `NetworkConfigField::ListenPort`, `DnsOriginDomain` | Rust never constructs them (`types.rs:946-961` call them reserved). Dart maps both (`networking.dart:804-828`). |
| `Capabilities._available`, `_decoders` | Written, never read (`types.rs:867, 871`) |
| `ScreenshareConfig.width`, `height` | `Arc<AtomicU32>` with no writer after construction (`types.rs:641-644`) |

### 2.4 Free functions, overlay, player

| Export | Dart callers |
| --- | --- |
| `generate_keys`, `peer_id_from_key`, `room_hash`, `validate_peer_id` | `profiles_controller.dart:371, 58, 55, 64`, `models/room.dart:28` |
| `screenshare_available` | **Unused** everywhere (`core/flutter/utils.rs:50-61`, confirmed with codegraph) |
| `rust_set_up`, `create_log_stream`, `log_frontend` | `main.dart:40, 41, 46` |
| `Overlay::new` | `main.dart:94` |
| `Overlay` `enable`, `disable`, `show`, `hide`, `set_font_height`, `set_background_color`, `set_font_color`, `screen_resolution` | `screens/settings/sections/overlay/overlay_settings.dart:55-180` |
| `Overlay::move_overlay` | `overlay/overlay_position_widget.dart:59` |
| `Overlay` instance fields `font_height`, `background_color`, `font_color` | Stored, never loaded (`core/overlay.rs:80-86, 320, 331, 342`). The window reads the process globals instead (`:49-51`). |
| `SoundPlayer::new`, `host`, `play`, `update_output_volume`, `update_output_device` | `main.dart:107-112`, `core/utils/sound_effects.dart:20`, `audio_settings.dart:230, 393` |
| `FlutterSoundHandle::cancel` | `main.dart:140, 150, 170` and five widget files |
| `load_ringtone` | `preferences_controller.dart:45` |

### 2.5 `TelepathyHandle` members that no binding uses

`call_slot`, `session_id`, `session`, `current_room_generation`, `start_manager_and_wait` and the infallible `start_session` (`core/internal.rs:182-219`) exist for the integration tests. `start_call` and `join_room` without an operation (`:231-234, 391-394`) serve `NativeTelepathy` and tests.

### 2.6 Dart members in the audited files with no caller in `lib/`

`StateController.setActiveContact`, `setActiveRoom`, `clearPending`, `isOnlineContact`, `isStartRequestPending` (`state_controller.dart:98-115, 249-255, 321-323, 226`). `ChatStateController.clearState`, `clearInput` (`chat_controller.dart:278-295`). `ProfilesController.tryAddRoom` (`profiles_controller.dart:314-321`). Some are called from tests.



## 3. Findings

Line counts in "Size" are production lines unless stated. I counted the regions named in each finding with `wc -l` and the line ranges I read, then estimated the replacement. Ranges show my uncertainty about the replacement, the removed side is measured.

### API-01: Dart rebuilds the call state machine from edge events that carry no call identity

- Kind: bug class, API shape
- Evidence:
  - `core/types.rs:137-144`. `CallState` is `Connected | Waiting | RoomJoin(peer) | RoomLeave(peer) | CallEnded(message, remote)`. No variant names the call, the peer or the slot generation.
  - The owner already has that identity. `CallSlotSnapshot { state, direct_peer, generation }` (`core/internal/call/slot.rs:62-66`) with eight states (`:16-28`).
  - `CallEnded` is emitted from 11 sites in 9 files (`core/internal.rs:484`, `directory/held_call.rs:142`, `room/controller.rs:112`, `runtime/manager/iteration.rs:360`, `call/controller/mod.rs:224`, `session/idle.rs:222`, `session/bootstrap.rs:424`, `session/negotiation/outgoing.rs:348`, `session/negotiation/incoming.rs:455, 482, 513`).
  - Dart keeps a parallel machine. `lib/controllers/state_controller.dart:15-37` holds `CallLifecycle { idle, connecting, active, ending }`, `_callAttempt`, `_nextCallAttempt`, `_startOperation`, `_startRequestPending`, four target fields and a status string whose value `'Inactive'` triggers a reset (`:269-292`). About 300 of the file's 455 lines implement it (`:15-37, 63-92, 98-292, 346-369, 409-437`).
  - The event handler has to guess which call an event belongs to. `lib/main.dart:180` reads `currentCallAttempt` when the event arrives and treats the event as belonging to that attempt.
  - The outcome of a start arrives twice, as the future of `startCall` and as events, in either order. `lib/widgets/contacts/call_start_lifecycle.dart:7-52` re-checks `isCurrentCallAttempt` and the lifecycle after each of four awaits.
  - `lib/core/utils/unseen_call.dart:12-25` ends a call that connects while Dart shows none.
  - Three hang-up handlers repeat the same five-step sequence (`contact_widget.dart:314-328`, `room_widget.dart:136-149`, `room_details_widget.dart:76-90`).
  - The incoming-call handler decides "busy" from the Dart copy (`main.dart:126`, `hasLiveCall`), after the core has already decided the slot was free and opened the prompt.
- Cost today:
  - Fix history of the Dart machine: `cd2923de` (issue 49), `82fc3db3` (dropped fast-fail messages), `d77b84e8` (connect and hang-up made atomic), `c58c00e9` (dial could not be cancelled), `cad6ee31` ("races around callback versus synchronous return cases", 2,646 insertions), `9f55e0bf` (room promotion blocked), `fbed690c` (recover after prompt timeout), `8f01b3ea`, `293eed3c` (the unseen-call guard).
  - Recorded failures where the core emitted a sequence the Dart machine could not follow: `docs/solutions/runtime-errors/accepted-call-ends-during-collision-2026-12-22.md` ("Connected, CallEnded and Connected for one accepted call", "The call screen closes but the microphone stays open", severity high), `session-teardown-ends-active-call-silently-2026-12-01.md` (no `CallEnded`, call screen stays up), `stale-session-reports-replacement-call-ended-2026-12-01.md`, `terminal-call-state-before-slot-release-2026-08-05.md`, findings directory-2 and directory-3 in `docs/findings/2026-12-18-network-race-audit/README.md` (`start_call` returns `Ok(())` and no call exists).
  - Tests that pin the Dart machine: `test/widgets/contacts/contacts_call_target_test.dart` (1,737 lines) and `test/controllers/state_controller_test.dart` (537 lines).
  - Still permitted today. Dart is in `connecting` before the core holds the slot, because `start_call` waits for runtime readiness and for a session to be published without the slot (`core/internal.rs:251-256, 295-300`). An offer from another contact in that window opens a core prompt, Dart answers `false` without showing it (`main.dart:126`), and the core records a decline and starts the Prompt Pause for that caller (`incoming.rs:411-428`). The caller is told "declined" and backed off although nobody saw the call.
  - Session statuses have the same shape. The map only ever inserts (`state_controller.dart:326-329`). ux-3 was a stale map after a manager restart, fixed by clearing on every non-active manager state (`docs/solutions/ui-bugs/session-statuses-after-manager-restart-2026-12-18.md`). Entries of deleted contacts are still never removed (noted in `docs/findings/2026-12-18-network-race-audit/flutter-ux.md`, ux-3 trigger).
  - Room membership is a `List` mutated by deltas on the persisted `Room` object (`state_controller.dart:311-319`, `room.dart:15`). A `RoomJoin` that arrives before promotion is dropped by `_activeRoom?.`, and a repeated `RoomJoin` counts a member twice in "N/M online" (`room_details_widget.dart:39-41, 63`). Emission order is the only thing that excludes the first today, and I did not check whether the core can repeat a join.
- Proposal: the slot publishes one value, and Dart renders it.

  ```rust
  // core/types.rs, plain data
  pub struct CallSnapshot {
      /// CallSlot generation. Changes for every new call, kept across a held call and its re-drive.
      pub call_id: u64,
      pub phase: CallPhase,
      /// Peer of a direct call or of a ringing offer.
      pub peer_id: Option<String>,
      /// Members currently connected in a room call.
      pub room_connected: Vec<String>,
      /// The most recent end. Dart shows it once per `call_id`.
      pub last_end: Option<CallEnd>,
  }
  pub enum CallPhase { Idle, Ringing, Dialing, Connecting, Active, Held, RoomWaiting, RoomActive, AudioTest, IdentitySwitch }
  pub struct CallEnd { pub call_id: u64, pub message: Option<String>, pub remote: bool }
  ```

  `CallSlot` builds the snapshot inside the lock that performs each transition and hands it to the frontend delivery (API-03). `CallSlot::end` already decides whether an end is reported (commit `9481aff1`), so it sets `last_end` itself and the 11 emit sites pass the message to `end`. The room controller updates `room_connected` through one slot method.

  `start_call` and `join_room` keep returning `Result<()>` for refusals. Everything after the request is admitted comes from snapshots.

  Dart keeps two things: `CallSnapshot call` and `PendingStart? request` (target plus the in-flight future, set on press and cleared when the future settles). The live row is `request?.target` or the snapshot's peer or room. `CallLifecycle`, the attempt counter, `promotePendingCallAttempt`, `handleConnectedEvent`, `settleStartAttempt`, `beginCallEnding`, `setStatus`, `isForUnseenCall`, `inAudioTest` and `Room.online` are deleted. Sounds and the "Call failed" dialog come from comparing the previous and the new snapshot in one reducer.

  Sessions follow the same rule as a smaller step. The directory emits `Inactive` for every session it drains and for a retired contact, so Dart keeps no rule about manager states.
- Invariants to keep:
  - A local hang-up shows no failure dialog. The slot records the hang-up per generation (`docs/CONCEPTS.md`, Hang-Up) and leaves `last_end.message` empty.
  - The slot is free before the frontend can react to an end (terminal-call-state-before-slot-release). The idle snapshot is produced by the release, so the order holds by construction.
  - Every end is reported once (`9481aff1`, `4efb3ee1`). One `last_end` per `call_id`, deduplicated in Dart by id.
  - A connected call is always visible (SEC-037, `293eed3c`). The snapshot is what Dart shows, so a connected call cannot be unseen.
  - A held call stays on screen and continues unnoticed on re-drive (Held Call). Same `call_id`, phase `Held` then `Active`.
  - A start cancelled before its directory turn is a successful no-op (Start Permit). Unchanged, `StartOperation` stays.
- Bug classes closed: an event applied to the wrong call, a call that exists in the core with nothing on screen, a screen stuck on a call the core has ended, the two orders of "future resolved" and "event arrived", busy decisions that differ between Dart and the core.
- Size: Rust adds 90 to 130 lines (types, snapshot construction in `slot.rs`, room membership method) and removes 30 to 50 (emit sites, `RoomJoin`, `RoomLeave`, `Waiting` emission). Dart removes 350 to 450 lines in `state_controller.dart`, `main.dart:163-229`, `call_start_lifecycle.dart`, `unseen_call.dart`, the three hang-up handlers and `mock_backend.dart:178-209`, and adds about 100 for the reducer. Tests shrink by an estimated 1,000 to 1,500 lines and need 300 to 500 new ones. About 12 files touched on each side.
- Risk: medium to high. FRB API change (`CallState` replaced). The CLI prints `call_state` events that system tests match, so the CLI should derive the old JSON from snapshot differences during the migration. No wire or storage change.
- Verification: `core/internal/call/slot.rs` unit tests cover transitions and can assert the snapshot per transition. `tests/core_integration_test/call/accepted_offers.rs` and `negotiation_races.rs` record call-state sequences and would assert snapshots. Gap: nothing tests the Dart handler in `main.dart` today, because it is a local closure (stated in `flutter-ux.md`, "Suspected").
- Confidence: medium to high on the diagnosis, medium on sizes. Reading `slot.rs` in full (owned by another reviewer) and a spike of the Dart reducer would raise it.

### API-02: The accept prompt returns its answer through a callback, so a late answer is lost and Dart shows a call that does not exist

- Kind: bug class, redundancy
- Evidence:
  - Trait: `get_accept_handle(&self, contact_id, ringtone, cancel: &Arc<Notify>) -> JoinHandle<bool>` (`core/internal/callbacks.rs:25-30`).
  - Three shapes of the same prompt. Flutter: a `DartFnFuture<Result<bool>>` plus the opaque `FrontendNotify` (`core/flutter.rs:21-22`, `core/flutter/callbacks.rs:36-53`, `core/types.rs:220-233, 363-374`). Native: a `oneshot::Sender<bool>` plus `watch::Receiver<bool>` (`core/native.rs:20-22, 330-353`). CLI: a request id map, two event kinds and an `accept_call` command (`rust/telepathy-cli/src/callbacks.rs:60-102`, `events.rs:42-49`, `runner.rs:493-508`).
  - `JoinHandle` is three different types by cfg, and `core/internal/runtime/mod.rs:61` says the web one is `pub` because "the public callback traits name it".
  - When the offer deadline wins, the core notifies the cancel, drops the handle and releases the slot. It emits nothing (`incoming.rs:306-329`, `directory/prompts.rs:110-112`). The same holds when the caller withdraws (`incoming.rs:330-389`).
  - Dart applies its own state when the prompt returns true: `stateController.setStatus('Connecting')` and `setPendingContact(contact)` (`main.dart:152-157`).
  - Dart runs a second 10 second timer for the same prompt (`lib/core/utils/dialog_utils.dart:117, 144`) beside `HELLO_TIMEOUT` (`core/internal.rs:64`).
- Cost today:
  - Reachable interleaving, derived by reading the code and never run. 1. The offer deadline fires, the core cancels the prompt and forgets the handle. 2. Before Dart's event loop runs the completion of `cancel.notified()` (`dialog_utils.dart:145`), it processes the user's tap on Accept (`:161`). 3. `acceptCall` returns true into a dropped handle and sets `Connecting` with a pending contact. 4. No `Connected` and no `CallEnded` follow. `hasLiveCall` stays true, so every later incoming call is declined at `main.dart:126` and device and profile changes are blocked (`state_controller.dart:92`) until the user presses hang-up, which the core logs as "end_call failed to end anything" (`core/internal.rs:329`). The window is the bridge latency between steps 1 and 2. A caller's `Withdraw` opens the same window.
  - The core already compensates for one variant of this race in the other direction (`incoming.rs:260-264` comment, `:449-456` "accepted_call_already_over").
  - Past fixes on this path: `docs/solutions/runtime-errors/crashed-accept-prompt-leaks-pending-slot-2026-12-01.md` (a panicking prompt task), `9aeeb5ec` (a throwing prompt ended the web core), `docs/solutions/ui-bugs/incoming-call-timeout-recovery-2026-07-31.md` (two timers popped the wrong route), the removed `get_contact` callback (`core-decides-who-may-open-a-session-2026-12-22.md`, whose prevention rule reads "Do not add callbacks that return a decision").
- Proposal: an identified prompt and a reply command.

  ```rust
  pub struct IncomingCall { pub prompt_id: u64, pub peer_id: String, pub ringtone: Option<Vec<u8>> }
  // observations
  IncomingCall(IncomingCall)
  IncomingCallClosed { prompt_id: u64 }
  // command
  pub fn answer_call(&self, prompt_id: u64, accept: bool) -> Result<()>;   // Err(PromptClosed) once the offer has ended
  ```

  The prompt registry in `directory/prompts.rs` stores a `oneshot::Sender<bool>` per prompt id where it stores a `JoinHandle<bool>` and an `Arc<Notify>` today. The negotiation awaits the receiver. Closing a prompt emits `IncomingCallClosed`. Dart shows the call only when `answer_call` returned `Ok`, or with API-01 simply follows the snapshot (phase `Ringing` with a `call_id`, and `answer_call(call_id, accept)`). Dart drops its own timer and closes the dialog on `IncomingCallClosed`.

  Removed: `get_accept_handle` and both implementations, `FrontendNotify`, the task per prompt, the `JoinError` branch (`incoming.rs:394-410`), the CLI's prompt map and watcher task.
- Invariants to keep:
  - The callee decides expiry (Offer Deadline). Unchanged, the deadline arm stays in the negotiation.
  - A parked prompt is adopted by the replacement session (Parked Accept Prompt). The registry entry is keyed by prompt id and outlives the session exactly as the transfer registry does now.
  - A prompt that fails to open or a frontend that never answers must release the pending slot (crashed-accept-prompt). No prompt task exists any more, and the deadline covers silence.
  - An accepted answer counts even when the prompt ends at the same moment (`incoming.rs:260-264`). `answer_call` is decided under the registry lock, so exactly one of "accepted" and "closed" wins and Dart is told which.
  - Prompt Pause accounting. Unchanged.
- Bug classes closed: an answer to a prompt the core has closed, prompt tasks that crash or panic, two timers for one prompt.
- Size: Rust removes 110 to 150 lines (`flutter/callbacks.rs:36-53`, `native.rs:330-353`, `types.rs:220-233, 363-374`, the error branch, CLI `callbacks.rs:60-102`) and adds 50 to 70. Dart changes about 60 lines with no net growth. 8 files.
- Risk: medium. FRB API change. The CLI protocol can stay as it is, it already has this shape.
- Verification: `race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot`, the prompt tests in `tests/core_integration_test/call/`, system test `test_a_call_whose_prompt_fails_to_open_is_declined`, `test/core/utils/dialog_utils_test.dart`. Gap: no test drives an accept that arrives after expiry, on either side.
- Confidence: high on the lost answer in the core (both arms read). Medium on reachability from the UI, because the Dart closure cannot be driven from a test today. A widget test with a held `cancel` future would settle it.

### API-03: Observations travel through awaited callbacks on three delivery paths, which reorders events of different kinds and needs a 380-line dispatcher

- Kind: over-engineering, bug class
- Evidence:
  - Three paths as listed in section 1. Video events and statistics do not pass through `FrontendEvents` (`video/call/mod.rs:46-50`, `media/statistics.rs:125-140`).
  - Each Flutter callback holds its own mutex across the Dart future (`core/flutter.rs:375-379`), and the Dart wrapper answers only after the handler's future completes. Two handlers are slow by design. `callState` loads and starts a sound before it returns (`main.dart:184, 211, 224-228`). `messageReceived` writes every attachment to disk before it returns (`chat_controller.dart:149-161`).
  - The dispatcher keeps invocation order with a manual single poll, exempt from the cooperative budget (`frontend_events.rs:315-333`), tracks completion separately, supersedes session statuses through a token map (`:285-308`), and offers three emission modes (`:112-146`) plus `flush_invocations` (`:166-174`).
  - Two production waits on a frontend answer remain: `Starting` (`runtime/endpoint.rs:41-47`) and `Connecting` (`session/connect.rs:286-296`). `docs/solutions/runtime-errors/frontend-callbacks-pin-resource-owners-2026-12-18.md` describes the second as a wait "which tests use as a hold point", and `manager-stopped-callback-pins-teardown-2026-12-01.md` says of the first "the `StartingGate` tests rely on that".
  - `CoreCallbacks` is a generic parameter of the handle and of its owners, with 28 bounds in 16 files (`rg "C: CoreCallbacks|CoreCallbacks \+"`).
  - The CLI funnels the seven callbacks back into one enum and one channel (`rust/telepathy-cli/src/callbacks.rs:42-169`).
- Cost today:
  - Reachable interleaving, derived by reading the code and never run. A contact sends chat message M1 with attachments, then M2, then hangs up. 1. The dispatcher invokes M1. Dart starts saving, so the `message_received` mutex stays held. 2. The dispatcher polls M2 once. It parks on the mutex and is not posted to Dart. 3. The dispatcher invokes `CallEnded` on the free `call_state` mutex. Dart ends the call and `ChatStateController._adoptCall(null)` clears the conversation (`chat_controller.dart:118-130`). 4. M1's save finishes, the mutex is released, M2 reaches Dart. `messageReceived` has no check that a call is on screen (`:133-145`) and adds M2 to the empty conversation. 5. The next call with any other contact adopts the chat from idle, and `_adoptCall` clears only on a contact-to-different-contact transition (`:123-126`). M2 is shown as a received message in the other contact's conversation. This is the mechanism of SEC-051 on the message list, which the SEC-051 fix did not cover. The core keeps such a message deliverable on purpose (`frontend_events.rs:148-154`, commit `912a3122`).
  - A `CallEnded` waits behind the `Connected` handler's sound loading for the same reason (suspected as ux-S2 in `flutter-ux.md`).
  - Fix history of the delivery machinery: `6f3ff1d9` (no owner waits for the frontend), `b79bd36a` (one unanswered status per peer, 117 lines), `c3aa96f1` (a waited status must not be superseded, failed one run in eight), `80dc0484` and SEC-048 (a throwing callback stopped all events), `912a3122` and SEC-049, SEC-045 (the CLI answered before its output was read), `9aeeb5ec`. Earlier: `manager-stopped-callback-pins-teardown`, where a detached-task fix reordered manager states.
  - A paused Dart isolate stops endpoint setup and dials at the two waits.
- Proposal: one ordered queue that the frontend pulls. The core never calls the frontend.

  ```rust
  // core/types.rs
  pub enum CoreEvent {
      Manager(ManagerState),
      Session { peer_id: String, status: SessionStatus },
      Call(CallSnapshot),                      // CallState until API-01 lands
      IncomingCall(IncomingCall),
      IncomingCallClosed { prompt_id: u64 },
      Video(VideoLifecycleEvent),
      Statistics(Statistics),
      Chat { call_id: u64, peer_id: String, message: ChatMessage },
  }
  pub struct EventBatch { pub cursor: u64, pub events: Vec<CoreEvent> }

  // core/internal/frontend_events.rs, replaces the dispatcher
  pub(crate) struct FrontendQueue { inner: std::sync::Mutex<Queue>, changed: tokio::sync::Notify }
  impl FrontendQueue {
      /// Never waits. A level event removes its unpulled predecessor (same peer for Session,
      /// any for Statistics and Call) and is appended at the tail.
      pub(crate) fn push(&self, event: CoreEvent);
      /// Confirms everything up to `after`, then resolves with all later events once there is one.
      pub(crate) async fn next(&self, after: u64) -> EventBatch;
  }

  // TelepathyHandle and flutter::Telepathy
  pub async fn next_events(&self, after: u64) -> EventBatch;
  ```

  Chat entries keep their per-call charge until a later `next` confirms them. Past 100 messages or 32 MiB unconfirmed the call ends as `FrontendUnresponsive` and its unpulled chat is dropped, as today.

  Dart runs one loop that awaits `nextEvents(after: cursor)` and feeds an importable reducer. The CLI runs the same loop and prints. `TelepathyHandle` loses its `C` parameter.

  Removed: `CoreCallbacks` and `CoreStatisticsCallback`, `FlutterCallbacks` with its mutexes and `notify`, `NativeCallbacks`, the dispatcher task, the three emission modes, `flush_invocations` and its three call sites (`core/internal.rs:446`, `runtime/manager/mod.rs:247`, `directory/held_call.rs:196`), the video forwarder task, `StatisticsPosts` and the statistics forwarder, `Hub::build_callbacks` in the CLI.

  The two waits need a decision from the owners of those tests. I recommend removing both from production and holding the tests with a scripted peer or stalled route, as phase 1 of the December fix plan did for every other hold. If a hold is still wanted, `FrontendQueue::confirmed(cursor)` gives the same signal.
- Invariants to keep:
  - No resource owner waits for the frontend (`6f3ff1d9`). `push` is synchronous and no frontend future exists in the core.
  - Emission order. One queue, which now also orders video and statistics against call states.
  - A stalled frontend holds bounded memory (`b79bd36a`). Level events replace their predecessor on `push`, chat is charged per call.
  - One failing handler costs one event (SEC-048). The Dart loop catches per event. The core cannot observe a handler at all, so the web panic path is gone.
  - Chat unanswered past the bound ends the call and is dropped, chat of a call that ended for another reason stays deliverable (`912a3122`). Same rule applied to queue entries.
  - The final `Stopped` is observable after `shutdown` returns. It stays in the queue and the frontend may pull it.
  - The acknowledgement of `start_manager` precedes `Active` (system test `test_start_manager_ack_precedes_active_event`). The CLI writes the acknowledgement before it prints pulled events, as now.
- Bug classes closed: any effect of a slow, stalled or throwing frontend handler on the core, reordering between event kinds, a delivery path added later that awaits the frontend, panics and `JoinError` from callback tasks.
- Size: Rust removes about 760 lines. `frontend_events.rs` production part 379 to an estimated 150 (minus 230), `flutter.rs:20-24, 319-379` (66), `flutter/callbacks.rs` (70), `native.rs:255-364` (110), `internal/callbacks.rs` (39), video forwarder (13), `statistics.rs:18-55, 123-140` (56), CLI `callbacks.rs` 170 to about 40 (130), generic bounds (about 50). It adds 150 to 200 (`CoreEvent`, queue, `next_events` on two layers, a test adapter). Net minus 450 to minus 650. Dart is about even (the callback wiring in `main.dart` becomes a loop and a reducer class). Generated code loses seven callback codecs. About 25 Rust files touched, mostly for the removed generic.
- Risk: high for the test suites, medium for behaviour. `tests/core_integration_test/frontend/parked_callbacks.rs` and `stalled_frontend.rs` are built around parked callbacks and need rewriting as "the queue is not pulled". I did not read those files. FRB API change. `start_manager` must take `&self` first, because a pending `next_events(&self)` holds the read lock of the opaque wrapper and `start_manager(&mut self)` takes the write lock (`core/frb_generated.rs`, `Telepathy_start_manager` uses `lockable_decode_async_ref_mut`). CLI JSON protocol unchanged.
- Verification: the unit test in `frontend_events.rs:424-496` maps to a queue test, the statistics ordering test in `statistics.rs:153-269` becomes unnecessary, `test/core/frontend_callbacks_test.dart` maps to a Dart loop test. Gap: no test today covers order between kinds, which is where the interleaving above lives.
- Confidence: medium. High that the interleaving exists as read. Medium on the replacement size and on long-poll cost at ten statistics samples per second. A prototype of the queue under the existing `FrontendEvents` method names, run against the integration suite, would raise it.



### API-04: Settings reach the core through three mechanisms, one field at a time, and are validated twice with different rules

- Kind: over-engineering, bug class, testability
- Evidence:
  - Mechanism one, setters on the client. Thirteen setters on `Telepathy` (`core/flutter.rs:233-316`), repeated in `core/native.rs:180-252` and `core/internal.rs:625-709`.
  - Mechanism two, shared mutable objects. `NetworkConfig` is an `AtomicU16` plus seven `Arc<StdRwLock<…>>` (`core/types.rs:376-401`), `CodecConfig` is four `Arc<Atomic…>` (`:786-801`), `ScreenshareConfig` holds an `Arc<RwLock<Option<RecordingConfig>>>` and two atomics (`:631-645`). Dart passes references into `Telepathy::new` (`core/flutter.rs:61-68`), the core clones the `Arc`s into its owners (`core/internal.rs:124-139, 166`), and Dart keeps mutating the same objects through their own methods (`network_settings_controller.dart:241-266`, `networking.dart:792`, `screenshare_settings.dart:224-230`).
  - Mechanism three, the overlay object with eight setters and six process globals (`core/overlay.rs:45-52, 284-349`).
  - Startup order. `main.dart:250-256` sets the identity and starts the manager. The ten setting calls follow at `:265-281`, three of them unawaited. A call that is set up before they land reads defaults, and the denoise flag is read once per call (`core/flutter.rs:267` doc).
  - Dart persists by reading the values back out of the core (`network_settings_controller.dart:160-200, 233-239`).
  - A network save is three separate steps in Dart: `networkConfig.update(…)`, `saveNetworkConfig()`, `restartManager()` (`networking.dart:791-864`). The comment at `:866-877` states that a failed restart leaves the new values live in memory and persisted, and that the API offers no way back. The restart is refused during a call, and Dart guards that with its own copy of the call state (`:636`).
  - `NetworkConfig::update` documents its own hazard: "the per-field setters above can leave the live config partially mutated" (`types.rs:446-461`), then takes five write locks up front (`:502-523`) and maps poison to `NetworkConfigField::BackendError`. `let _ = listen_port;` with a comment about a branch that does not exist (`:496-500`).
  - Validation exists twice. Dart: `networking.dart:513-579, 653-707`. Rust: `types.rs:473-494, 1037-1056`. The rules differ. Dart accepts a DNS endpoint with any host (`networking.dart:537-555`), Rust requires a `SocketAddr` (`types.rs:483`). Dart requires the origin domain to end with a dot (`:561`), Rust checks nothing. Dart requires http or https for relays (`:527`), Rust accepts whatever `RelayUrl` parses.
  - Opaque config types cannot be built in a widget test. `network_settings_controller.dart:319-361` adds a `NetworkConfigBuilder` seam and says why ("the native library is not loaded in `flutter test` and the `NetworkConfig` type is a `RustOpaque`"). The test tree carries `_FakeNetworkConfig` twice, `MockAppNetworkConfig`, `_FakeCodecConfig` twice, `MockAppCodecConfig`, `_FakeScreenshareConfig`, `MockAppScreenshareConfig` and three `Capabilities` fakes. Mock mode loads the Rust library only because of these types (`lib/mock_main.dart:23-25`).
- Cost today: the partial-mutation bug that produced `update` (`types.rs:1492-1495` "Regression guard for the partial-mutation bug"), 565 lines of `NetworkConfig` tests of which 138 poison a lock from a second thread (`:1613-1750`), a 1,066-line settings widget of which roughly 200 lines track saved baselines against values read back from the core, 794 and 709 lines of Dart tests around the fakes.
- Proposal: settings are plain values that cross the bridge whole.

  ```rust
  pub struct NetworkSettings {
      pub listen_port: u16,
      pub bind_addresses: Vec<String>,
      pub relays: Option<Vec<String>>,
      pub dns: Option<DnsSettings>,          // endpoint and origin domain travel together
      pub pkarr_relay: Option<String>,
  }
  pub struct CodecSettings { pub enabled: bool, pub vbr: bool, pub residual_bits: f32, pub vbr_effort: u8 }
  pub struct AudioSettings {
      pub input_device: Option<String>, pub output_device: Option<String>,
      pub input_volume_db: f32, pub output_volume_db: f32, pub rms_threshold: f32,
      pub denoise: bool, pub play_custom_ringtones: bool, pub efficiency_mode: bool,
  }
  pub struct Settings { pub network: NetworkSettings, pub codec: CodecSettings, pub audio: AudioSettings }

  impl Telepathy {
      pub fn new(host: Arc<Host>, settings: Settings, screenshare: &ScreenshareConfig, overlay: &Overlay)
          -> Result<Telepathy, SettingsError>;
      pub fn set_audio_settings(&self, settings: AudioSettings) -> Result<(), DartError>;
      pub fn set_codec_settings(&self, settings: CodecSettings);
      /// Validates, refuses while the call slot is held, swaps and restarts. Nothing changes on error.
      /// Returns the canonical form for the form fields.
      pub async fn apply_network_settings(&self, settings: NetworkSettings)
          -> Result<NetworkSettings, SettingsError>;
  }
  #[frb(sync)] pub fn check_network_settings(settings: NetworkSettings) -> Result<NetworkSettings, SettingsError>;
  pub struct SettingsError { pub field: SettingsField, pub message: String }
  ```

  Inside the core the parsed form (`Vec<IpAddr>`, `RelayMap`, `SocketAddr`, the test-only lookup and TLS overrides of `types.rs:588-613`) is one value behind one lock in `RuntimeIntent`. The audio atomics stay where they are, `set_audio_settings` stores into them. The denoise model and the ringtone keep their own setters because they carry megabytes. Mute and deafen stay as they are, they are call controls.

  Dart keeps plain Dart values in its controllers, persists them directly, validates the network form by calling `check_network_settings` and routes `error.field` to the input as it does now. The duplicate validators go.

  `ScreenshareConfig` and `Overlay` keep their shape in this finding. Their dead fields are listed in API-10.
- Invariants to keep:
  - A rejected network change leaves the live configuration untouched. Parsing returns a value or an error before any state exists, so partial application cannot be written.
  - The error names the field. `SettingsError` keeps the field tag.
  - Settings saved but never applied must be impossible. `apply_network_settings` checks the slot before the swap and persists only after `Ok`.
  - Live changes of volume and threshold during a call still apply. Same atomics.
  - Custom ringtone bytes are validated where they are stored (`core/internal/media/controls.rs:121-131`). Unchanged.
  - The persisted screenshare bytes stay readable (`types.rs:1132-1184`). Unchanged.
- Bug classes closed: partially applied settings, a call that starts with default settings, configuration applied in memory while the restart failed, drift between two validators.
- Size: Rust removes 350 to 450 lines (`types.rs:403-629` about 227, `:803-861` about 45, poison helper and its test about 160, eight setters on three layers about 130) and adds about 160. Dart removes 150 to 250 (`networking.dart:513-579`, the builder seam, `main.dart:265-281`, read-back code). Test fakes for the three config types disappear, which I did not count. About 15 files.
- Risk: medium. FRB API change. No storage change, Dart's preference keys stay.
- Verification: `types.rs:1190-1611` retargets to the parse function. `test/controllers/network_settings_controller_test.dart` and `test/screens/settings/sections/networking_test.dart` cover load, save and error routing and get simpler. Gap: nothing tests that settings are in place before the first call can start.
- Confidence: high on the duplication and the three mechanisms, medium on sizes.

### API-05: `flutter::Telepathy`, `NativeTelepathy` and the CLI repeat the handle by hand and have drifted

- Kind: redundancy
- Evidence:
  - `core/flutter.rs:52-53` "Mirrors `impl NativeTelepathy` 1:1; both forward to `impl TelepathyHandle`". `core/native.rs:54-253` is 200 lines of forwards.
  - `NativeTelepathy` has one consumer, the CLI (`rg NativeTelepathy rust`). Thirteen integration test files use `TelepathyHandle` directly.
  - Drift between the mirrors. `NativeTelepathy` has no `prepare_identity_switch`. Its `start_call` and `join_room` take no cancellation (`native.rs:91-107` against `flutter.rs:107-133`), so the CLI aborts a task to cancel a join (`rust/telepathy-cli/src/callbacks.rs:18-19`). The CLI reports "NativeTelepathy does not currently expose list device APIs" (`runner.rs:586-589`) although `native.rs:243` does.
  - `audio_test` registers when it is called on the native side (`native.rs:140-146`, commit `20ae316b`, whose message explains that an `end_call` right behind the request otherwise finds nothing to end). The Flutter side wraps it in `async fn` (`flutter.rs:195-197`), so registration happens at the first poll of a bridge task with no ordering against a following `end_call`. Dart's 100 ms debounce on the test button (`audio_settings.dart:261-274`) is what separates the two calls.
  - The key length check exists four times (`flutter.rs:145-147, 171-173`, `native.rs:123-125`, `flutter/utils.rs:21-23`) and shares a message constant to stay in sync (`types.rs:1007-1010`).
  - `start_manager` is the only `&mut self` method (`core/internal.rs:173`). The CLI therefore wraps the client in `Arc<RwLock<…>>` and takes a read lock for every command (`runner.rs:25, 129, 136, 145, 179`).
  - The handle carries pairs for its wrappers: `start_call` and `start_call_with_operation`, `join_room` and `join_room_with_operation`, `start_session` and `try_start_session`, `start_manager` and `start_manager_and_wait` (`core/internal.rs:173-234, 391-401`).
- Cost today: every API change is made three times plus generated code, and the list above shows it is not always made three times.
- Proposal: delete `NativeTelepathy`. The CLI holds a `TelepathyHandle`, which is already public (`core/lib.rs:13-14`). `ManagerHandle::start` takes `&self` behind its own lock, so no outer lock is needed. The handle parses the key once (`set_identity(&self, key: &[u8], …)`). `audio_test` on the Flutter side becomes a sync registration plus an awaited result, or with API-01 a plain `start_audio_test()` whose progress is the `AudioTest` phase. `flutter::Telepathy` stays as the one adapter that converts errors. The `native` cargo feature stays, it selects the task spawner (`core/internal/runtime/mod.rs:14-41`).
- Invariants to keep: the CLI JSON protocol (`docs/CLI.md`), an `end_call` sent right after `audio_test` stops the test (`20ae316b`, test in `audio_streams.rs`), `start_manager` returns before `Active`.
- Bug classes closed: a capability present in one mirror and missing in another.
- Size: minus 230 lines now (`native.rs:24-253`), minus 15 in `internal.rs` for the duplicate entry points, plus or minus 10 in the CLI. With API-03 the remaining 110 lines of `native.rs` go as well. 4 files.
- Risk: low. No FRB change. The CLI crate changes its import.
- Verification: `rust/telepathy-cli/tests/cli_integration_test/` and the system scenarios cover every CLI command.
- Confidence: high.

### API-06: `Contact` is an opaque Rust object with two identifiers, and fakes that merge the two hide real lookups by the wrong key

- Kind: bug class, testability, redundancy
- Evidence:
  - `core/types.rs:50-67`. `Contact` has `id` (a UUID string) and `peer_id`. It is opaque in Dart with ten bridge methods (`:69-135`). `pub_clone` exists because an opaque handle must be cloned to pass it by value (`main.dart:252-254`, `profiles_controller.dart:478-479`).
  - The core uses `contact.id` at one production site, to tell Dart which contact is calling (`incoming.rs:213`, then `main.dart:124`). Everything else is keyed by peer id.
  - Dart's contact map is keyed by `id` (`profiles_controller.dart:248, 562`).
  - Two production lookups use a peer id as that key: `lib/widgets/contacts/room_widget.dart:321-324` (`_memberName`) and `lib/widgets/contacts/add_entry_dialog.dart:569`. Both always miss with real contacts. The edit-room dialog shows "Anonymous" for members who are contacts, and the add-room chips show a truncated peer id where the nickname should be. `room_details_widget.dart:27-30` does the same lookup correctly by scanning values.
  - Neither mock mode nor the tests can see this. `MockContact.id()` returns the peer id (`lib/core/testing/mock_backend.dart:53-57`) and `FakeContact.peerId()` returns the id (`test/support/fake_contact.dart:16-29`).
  - Because a `Contact` can only be built by the Rust library, `ProfilesController` takes four injected functions (`profiles_controller.dart:14-27, 52-61`) and the tree carries `MockContact`, `MockPublicKey`, `FakeContact` and `FakePublicKey`.
  - One edit is spread over several calls. A nickname keystroke is a sync bridge call (`contact_widget.dart:139-142`). A volume change is `contact.setOutputVolume`, then `telepathy.setContactOutputVolume(contact)`, then `saveContact`, which queues `updateContact` and a JSON write that reads three accessors per contact (`contact_widget.dart:150-162`, `profiles_controller.dart:277-290, 660-666`). Adding is `addContact`, `saveContact`, `startSession` (`add_entry_dialog.dart:270-283`). Deleting is `removeContact` plus `stopSession` (`contact_widget.dart:109-111`).
  - The volume range is written three times with two out-of-range policies in Rust (reset to zero in `from_parts`, clamp in the setter, `types.rs:25-48`) and once more in Dart (`profiles_controller.dart:34-35, 1013-1027`) and in the slider (`contact_widget.dart:163-164`).
- Cost today: the two lookup bugs above, SEC-050 and "a renamed contact keeps its old name in call messages" (`docs/solutions/runtime-errors/core-decides-who-may-open-a-session-2026-12-22.md`), ux-2 and facade-1 (contact removal semantics differed between the two lists).
- Proposal: one identifier and a plain value.

  ```rust
  // bridge type, plain fields
  pub struct Contact { pub peer_id: String, pub nickname: String, pub output_volume_db: f32 }

  impl Telepathy {
      /// Validates the peer id, clamps the volume, admits the contact and applies the volume to a live stream.
      pub fn put_contact(&self, contact: Contact) -> Result<(), DartError>;      // replaces update_contact and set_contact_output_volume
      pub async fn remove_contact(&self, peer_id: String);                        // today's stop_session
      pub async fn start_session(&self, peer_id: String) -> Result<(), DartError>;
      pub async fn start_call(&self, peer_id: String, operation: &StartOperation) -> Result<(), DartError>;
  }
  ```

  The crate keeps its own `Contact` with a parsed `PublicKey` and one `TryFrom` at the boundary. Dart holds ordinary objects keyed by peer id. Loading re-keys stored contacts by the `peerId` inside each record, so the storage format stays readable in both directions (an older build treats the map key as an opaque id).
- Invariants to keep: the core admits only contacts it was given (SEC-050), a contact update and a profile switch stay ordered (the `_enqueue` queue in `profiles_controller.dart:860-871` stays), removal retires only that contact (facade-1), a stored volume out of range loads as a valid value.
- Bug classes closed: lookups by the wrong identifier, fakes that differ from the real object in identity, a contact edited in Dart and stale in the core.
- Size: Rust removes about 60 lines (`types.rs:69-135` shrinks to a conversion) and 10 generated functions plus the `PublicKey` opaque. Dart removes about 120 (the four injected functions, `MockContact`, `MockPublicKey`, `FakeContact`) and edits 33 accessor call sites in 11 files and 27 in tests.
- Risk: medium. FRB API change and a storage read path that must accept the old keys.
- Verification: `test/controllers/profiles_controller_test.dart` (751 lines) covers load and save. `test/widgets/contacts/contact_room_dialogs_test.dart` covers the dialogs with fakes whose id equals the peer id, so a regression test with distinct ids is needed first and would fail today.
- Confidence: high on the two wrong lookups (both sites and the map's key read). Medium on the migration size.

### API-07: Limits are written on both sides of the bridge

- Kind: redundancy, bug class
- Evidence:

  | Limit | Rust | Dart |
  | --- | --- | --- |
  | Contact volume, plus or minus 15 dB | `core/types.rs:26-27` ("keep in sync with the contact volume slider") | `profiles_controller.dart:34-35`, `contact_widget.dart:163-164` |
  | Identity key, 32 bytes | four checks, see API-05 | `profiles_controller.dart:43, 624` |
  | Files per message, 50 | `core/internal/call/chat.rs:20` | `chat_controller.dart:35` |
  | Message frame, 8 MiB | `core/internal.rs:80` | `chat_controller.dart:36` (8 MiB minus 128 KiB), text in `chat_input_controller.dart:74-75` |
  | Message text, 64 KiB | `chat.rs:17` | none, the send fails after the copy |
  | Room members, 256 | `core/internal/room/join.rs:19, 87` | `models/room.dart:7`, `add_entry_dialog.dart:395, 425` |
  | Prompt lifetime, 10 s | `core/internal.rs:64` | `dialog_utils.dart:117` |
  | Network fields | `types.rs:473-494` | `networking.dart:513-579`, different rules (API-04) |
  | Residual bits, 2 to 8 | none (`types.rs:837-839` stores any `f32`) | `network_settings_controller.dart:254`, `audio_settings.dart:425` |
  | Video bitrate, 0.5 to 10 Mbit/s | none (`types.rs:730`) | `lib/core/constants/audio_constants.dart:1-2` |
  | VBR effort | `types.rs:816-824, 844-846` | fetched from Rust through `maxVbrEffort()`, the one limit with a single source |

- Cost today: each pair is a comment asking the next editor to change two files. Two limits are enforced only in Dart, so the CLI and any other frontend bypass them.
- Proposal: follow the VBR effort pattern for all of them. One sync function `limits() -> Limits` returns a plain struct (`max_chat_files`, `max_chat_bytes`, `max_chat_text_bytes`, `max_room_members`, `contact_volume_db` range, `residual_bits` range, `video_bitrate` range). The core enforces every one of them where the value enters. Dart reads the struct for sliders, counters and the pre-checks that exist to avoid reading a large file (SEC-022 to SEC-024). The prompt lifetime leaves Dart with API-02.
- Invariants to keep: the composer refuses a file before reading it (`docs/solutions/runtime-errors/composer-accepts-what-one-message-carries-2026-12-22.md`). It still does, with numbers from `limits()`.
- Bug classes closed: a limit changed on one side only, a limit enforced only by one frontend.
- Size: Rust plus 40 to 60 (struct, function, two missing range checks). Dart minus 15 to 25. 8 files.
- Risk: low. One added bridge function.
- Verification: `test/widgets/chat/chat_paste_limits_test.dart`, `chat_pick_race_test.dart`, `add_entry_dialog_test.dart` cover the Dart checks. Gap: no Rust test for residual bits or bitrate bounds, because no bound exists.
- Confidence: high.

### API-08: A chat message is a mutable opaque handle built in two steps, and a received message does not say which call it belongs to

- Kind: API shape, bug class
- Evidence:
  - `core/types.rs:157-195`. `ChatMessage` has `text`, `receiver`, a timestamp and attachments, no sender and no call. `is_sender(identity)` compares the receiver with a peer id that Dart supplies (`:171-173`). SEC-027 was a wrong sender attribution through exactly that parameter.
  - Sending is `build_chat` (sync, copies every attachment across the bridge into a Rust object, `core/flutter.rs:199-207`) followed by `send_chat(&mut message)`, which moves the bytes back out of the object (`core/internal/call/chat.rs:50-58`), followed by `message.clearAttachments()` in Dart (`chat_widget.dart:87-96`), which by then has nothing to clear.
  - Receiving is `attachments()`, which clones every attachment (`types.rs:181-186`), then saving, then `clearAttachments()` so the Rust copy is freed (`chat_controller.dart:134, 164`, SEC-019).
  - A displayed row makes four sync bridge calls per build (`chat_widget.dart:124-125`, `message_item.dart:26, 54, 64`), two of which copy the text.
  - Dart attributes a received message to whatever call is on screen (`chat_controller.dart:136`) and adds it with no check that a call is on screen (`:137-145`). `_adoptCall` clears only when one contact replaces another (`:123-126`).
- Cost today: the interleaving in API-03 ends in this code. SEC-051 and the three "chat work outlives its call" fixes (`docs/solutions/runtime-errors/chat-work-outlives-its-call.md`) added a Dart-side `callGeneration` because the bridge offers no call identity. SEC-019 and SEC-027 came from the handle's shape.
- Proposal:

  ```rust
  pub struct ChatAttachment { pub name: String, pub data: Vec<u8> }
  pub struct ReceivedChat {                    // plain data, moved to Dart once
      pub call_id: u64, pub peer_id: String,
      pub text: String, pub sent_at_ms: i64, pub attachments: Vec<ChatAttachment>,
  }
  impl Telepathy {
      /// Checks limits, moves the attachments into the call's port. Returns the timestamp shown in the row.
      pub async fn send_chat(&self, peer_id: String, text: String, attachments: Vec<ChatAttachment>)
          -> Result<i64, DartError>;
  }
  ```

  Dart keeps its own small row model (text, time, sent or received). A received message whose `call_id` is not the call on screen is dropped. `callGeneration` in Dart can become the `call_id` of API-01.

  A one-line Dart fix is available before any API change: `messageReceived` returns early when the chat is not active, and `_adoptCall` clears whenever the contact changes, including from idle.
- Invariants to keep: one frame carries one message within the limits (`chat.rs:31-37`), attachment bytes are not retained after delivery (SEC-019), a send fails with `NoActiveCall` when the call is gone (`chat.rs:39-47`), the per-call backlog bound (API-03).
- Bug classes closed: a message shown in another call, sender attribution that depends on a value from Dart, retained attachment copies.
- Size: Rust removes about 40 lines (`types.rs:169-195`, `build_chat` on three layers) and 8 generated functions, adds about 25. Dart changes about 40 lines and loses `FakeChatMessage`.
- Risk: low to medium. FRB API change. No wire change.
- Verification: `test/controllers/chat_controller_test.dart`, `test/widgets/chat/chat_send_race_test.dart`, `tests/core_integration_test/chat.rs`. Gap: no test delivers a message after its call has ended, the case of API-03.
- Confidence: high on the shape and on the missing check in Dart. Medium on the reachability of the full interleaving, see API-03.



### API-09: Starting a screen share asks two questions that the start command already answers

- Kind: redundancy
- Evidence:
  - `lib/widgets/call/call_controls.dart:121-177`. `_toggleScreenshare` awaits `videoCapabilities()` (`:141`), re-checks the call, awaits `isSourceConfigured` (`:154`), re-checks again, then awaits `requestDisplay` (`:160`) and switches on an outcome that carries the same reasons (`:162-173`).
  - `request_video_source` runs the same checks in the same order. `ScreenshareConfig::prepare_video_sender` returns the send-unavailable reason or `SourceUnavailable` from `VideoCapabilities::formats`, then `ConfigurationUnavailable` when no recording configuration is saved (`core/types.rs:347-361, 697-709`).
  - `VideoControlActions` has four members, two of them for the pre-queries (`call_controls.dart:14-26`).
- Cost today: two extra bridge round trips per press, two extra re-validation points, and the suspected defect flutter-2-S1 (an error dialog opened on a disposed context) sits in the pre-query branch (`docs/findings/2026-12-18-network-race-audit/flutter-2.md`).
- Proposal: the handler calls `stop` or `request` and shows the outcome. `Telepathy::video_capabilities` and `NetworkSettingsController.isVideoSourceConfigured` lose their only caller.
- Invariants to keep: the user sees the specific reason. `VideoStartOutcome::Unavailable(reason)` carries it.
- Bug classes closed: acting on a capability answer that is stale by the time the request runs.
- Size: Dart minus 35 to 45 lines, Rust minus about 10 on three layers. 5 files with tests.
- Risk: low. One bridge function removed.
- Verification: `test/widgets/call/call_controls_test.dart` (608 lines) drives the handler through `VideoControlActions`.
- Confidence: high.

### API-10: Dead and accidental exports

- Kind: redundancy
- Evidence: the entries marked **Unused** or "never" in section 2, in short:
  - `screenshare_available` (`core/flutter/utils.rs:50-61`), no caller in any language.
  - `FrontendNotify::notify` (`core/types.rs:369-373`).
  - `Contact::get_peer_id` is exported by accident and drags the opaque `PublicKey` type into Dart, where the mock and the test fake must implement it.
  - `ChatMessage` has two `pub` fields, which generates a getter and a setter each. Three of the four are unused.
  - `SessionStatus::Unknown`, `NetworkConfigField::ListenPort`, `NetworkConfigField::DnsOriginDomain` are never constructed in Rust.
  - Four generated `default_` constructors have no caller (`NetworkConfig`, `CodecConfig`, `Capabilities`, `Statistics`).
  - `Capabilities._available` and `_decoders` are written and never read. `ScreenshareConfig.width` and `height` are atomics without a writer. `Overlay` keeps three instance fields it never loads.
  - `let _ = listen_port;` (`types.rs:496-500`).
  - The CLI answers `list_devices` with "not supported" (`rust/telepathy-cli/src/runner.rs:586-589`).
  - Dart members with no caller in `lib/` (section 2.6).
- Cost today: generated code and fakes for things nobody calls, and enum arms in Dart for values that cannot arrive (`networking.dart:804-808, 824-828`).
- Proposal: delete them. Mark `get_peer_id` and the unused defaults with `frb(ignore)`, make the `ChatMessage` fields `pub(crate)` with a `text()` accessor. Replace `SessionStatus::Unknown` with a nullable lookup in Dart.
- Invariants to keep: none beyond compiling. `Overlay::default` and `ScreenshareConfig::default` stay, a Dart test uses them.
- Bug classes closed: none.
- Size: Rust minus 60 to 90 hand-written lines, several hundred generated lines on each side (not measured). Dart minus 60 to 80. About 12 files.
- Risk: low. FRB regeneration.
- Verification: compilation and the existing suites.
- Confidence: high for every item traced with `rg` over `lib/`, `test/` and `rust/`. I did not search `system-tests/browser` for Dart entry points.

## 4. Target API and migration

### 4.1 Target surface

| Group | Members |
| --- | --- |
| Lifecycle | `Telepathy::new(host, settings, screenshare, overlay)`, `start_manager`, `restart_manager`, `shutdown` |
| Observations | `next_events(after) -> EventBatch` with `CoreEvent` (API-03), carrying `CallSnapshot` (API-01), `IncomingCall` (API-02), `ReceivedChat` (API-08) |
| Identity and contacts | `set_identity(key, contacts)`, `prepare_identity_switch` and `commit`, `put_contact`, `remove_contact`, `start_session(peer_id)` |
| Calls | `new_start_operation`, `start_call(peer_id, op)`, `join_room(members, op)`, `answer_call(prompt_id, accept)`, `end_call`, `start_audio_test` |
| In-call | `send_chat(peer_id, text, attachments)`, `request_video_source`, `stop_video_source`, `set_muted`, `set_deafened` |
| Settings | `set_audio_settings`, `set_codec_settings`, `apply_network_settings`, `check_network_settings`, `set_custom_ringtone`, `set_model`, `limits()` |
| Unchanged | `list_devices`, key helpers, logging, `SoundPlayer`, `Overlay`, `ScreenshareConfig` |

By my count this takes the bridge from 119 exported functions to about 70 and from 14 opaque types to 8 (`Telepathy`, `StartOperation`, `PreparedIdentitySwitch`, `Overlay`, `SoundPlayer`, `FlutterSoundHandle`, `ScreenshareConfig` with `Capabilities` and `RecordingConfig` counted as one family, `ArcHost`).

### 4.2 Migration in small steps

Each step compiles, ships and can be reverted alone. Steps 1 to 4 change no behaviour of the core.

1. Dart only. `messageReceived` ignores a message when no call is shown and `_adoptCall` clears on every contact change (API-08). The two contact lookups use the peer id (API-06). Add the widget tests that fail today: a late message after a call, and dialogs with contacts whose id differs from the peer id.
2. Delete dead exports (API-10).
3. Delete `NativeTelepathy`, make `start_manager` take `&self`, parse the key once (API-05).
4. Add `limits()` and the two missing range checks (API-07). Drop the screen-share pre-queries (API-09).
5. Add `prompt_id`, `answer_call` and the closed notification. The accept callback keeps opening the dialog and stops returning the answer (API-02).
6. Put `FrontendQueue` under the existing `FrontendEvents` method names. One adapter task per binding pulls the queue and calls today's callbacks in order. Move video events and statistics onto the queue. This step alone gives one order for all kinds. Then expose `next_events`, move Dart and the CLI to the loop, and delete `CoreCallbacks`, both callback structs and the generic parameter (API-03).
7. Settings as values, one group per change: codec, audio, network with `apply_network_settings` (API-04).
8. `ReceivedChat` with `call_id` and the one-step `send_chat` (API-08).
9. `CallSnapshot` from the slot, sessions reported `Inactive` on drain, the Dart machine replaced by the reducer. The CLI derives its current `call_state` JSON from snapshot changes until the system tests move (API-01).
10. `Contact` as a plain value keyed by peer id, with the storage read path for old keys (API-06).

### 4.3 The mock backend under this API

Today `MockTelepathy` implements the full `Telepathy` interface, 22 of its methods with empty bodies (`lib/core/testing/mock_backend.dart:150-334`). It drives `StateController` directly through `updateSession`, `handleConnectedEvent`, `promotePendingCallAttempt`, `setStatus('Waiting for peers')`, `roomJoin` and `setSessionManager` (`:160-239`). The production handlers `callState` and `acceptCall` in `main.dart` never run in mock mode, so sounds, the end-of-call dialog, incoming calls and the unseen-call guard are outside what mock mode shows. Chat and identity switching throw `UnimplementedError` (`:222-226, 324-327`). The mock needs `MockContact`, `MockPublicKey`, `MockStartOperation`, `MockArcHost`, four injected functions, a hand-written key in real secure storage (`:365-376`) and the loaded Rust library for the three config types (`lib/mock_main.dart:23-25`). The test tree repeats the idea with at least ten more classes that implement `Telepathy`.

With the target API the mock is one class with two parts. The first is a queue of `CoreEvent` values behind `nextEvents`. The second is the fifteen or so commands, each of which appends the events the real core would produce after a delay: `startCall` appends a `Dialing` snapshot and then an `Active` one, `endCall` appends `Idle`. A scenario is a list of events to append at start, for example a ringing `IncomingCall`, a room with three connected members, or a chat message with an attachment. Every event runs through the production reducer, so mock mode and production share all code above the bridge. Contacts and settings are plain Dart values, so the mock needs no Rust library and no fake contact. The same class with a manual clock replaces the per-test `Telepathy` fakes. I estimate `mock_backend.dart` at about 200 lines instead of 456 while covering incoming calls, chat and call ends, which it does not cover now.

## 5. Considered and rejected

1. **Push events with a bridge `StreamSink<CoreEvent>`.** The log stream already works this way (`core/flutter/logging.rs:187-190`). Rejected for observations because a sink gives the core no signal that Dart consumed anything. A stalled isolate would queue session statuses (one per peer per second from the connection monitor) and chat without bound, which is what `b79bd36a` and the chat backlog exist to prevent. Pulling makes consumption explicit with no extra acknowledgement call.
2. **One `watch<AppState>` holding everything.** Rejected as the only channel. Chat, prompt answers and the reason of a call end are edges, and the integration tests and the CLI protocol assert exact transition sequences that a single coalescing value would skip. The proposal uses values for levels inside an ordered queue.
3. **Annotate `TelepathyHandle` for the bridge and drop `flutter::Telepathy`.** Rejected. The handle is generic over the audio host, returns the internal error type and exposes test observers (`call_slot`, `session`) that must not reach Dart.
4. **Generate both mirrors from one macro.** Rejected. Deleting `NativeTelepathy` leaves one adapter, and a macro for 250 lines of forwards adds indirection for no reader.
5. **Typed end reasons in place of message strings.** Rejected for now. The messages are canonical and tested in Rust (`82fc3db3`) and matched by system tests. Only the empty string as "show nothing" should become an `Option` when the snapshot lands.
6. **Move profile and contact persistence into Rust.** Rejected. Secure storage is a Flutter plugin with per-platform keychains, and the session-only fallback (`profiles_controller.dart:96-104, 135-159`) is UI behaviour.
7. **Have the core push device-list changes.** Rejected. The core would poll cpal exactly as Dart does, and Dart polls only while the audio settings page is open (`audio_settings.dart:35, 89-95`).
8. **Fold `SoundPlayer` into `Telepathy` so `ArcHost` stays in Rust.** Rejected as a finding. It saves one opaque type and a seven-line mock, and the player is needed before the backend exists.
9. **Drop `StartOperation` and let `end_call` cancel a start in flight.** Deferred. It needs a registration at the facade like the audio test's, and the no-op contract of a cancelled start has its own tests (`tests/core_integration_test/call/public_start.rs`). Worth a second look after API-01.
10. **Keep the Dart callbacks and stop awaiting their futures.** Rejected. It removes the per-kind queueing but loses the chat backlog signal, and the accept prompt still needs a reply.
11. **Statistics as a getter that Dart polls.** A workable alternative to a coalesced queue entry. Rejected as the default because it adds a Dart timer and a second path. Keep it in reserve if ten long-poll returns per second prove costly.
12. **An `OverlaySettings` value in `Settings`.** Left out. The overlay is Windows only and its internals belong to another review. Only its dead fields are listed.

## 6. Cross-subsystem observations

- **Call end reporting.** Eleven sites emit `CallEnded` and each must agree with `CallSlot::end` about whether to speak. The slot could publish the end itself (API-01). Owner: call and session reviewers.
- **Session status arbitration.** Workers emit statuses and ask the directory each time whether the emission is current (`StatusDecision::Emit | Stale | SuppressedActiveSession`, `core/internal/session/bootstrap.rs:442-461`, `session/connect.rs:273-311`). A drained session emits nothing, which is why Dart clears its map on manager states. If the directory published the per-peer level in the turn that changes it, both the arbitration and the Dart rule would go.
- **Production waits that serve tests.** `emit_and_wait` for `Starting` and `Connecting` (API-03). The repository's test policy asks for no test-only production code.
- **Three `JoinHandle` types.** `core/internal/runtime/mod.rs:14-41` selects the bridge's, tokio's or a web shim by cfg. `abort_room_task` aborts only in the native build and is a no-op in the Flutter build (`core/internal/room/mod.rs:78-84`), while the comment above `RoomTaskOutcome` says the task "is aborted before this verdict is returned" (`:39-50`). Tests run the native variant.
- **Process globals behind the overlay.** `LATENCY`, `LOSS`, `CONNECTED` and three style values are `lazy_static` globals (`core/overlay.rs:45-52`) written by the statistics collector and the call controller (`media/statistics.rs:93-94, 117-119`, `call/controller/mod.rs:370`). Two handles in one process share them.
- **`END_CALL_SLOT_RELEASE_TIMEOUT`.** Its comments still justify the five-second fallback with "a controller parked on a stalled frontend callback" (`core/internal.rs:56-60, 359-366`), which `6f3ff1d9` removed. Whether any path still reaches the timeout deserves a check by the call reviewer.
- **Room identity.** `room_hash` uses `std::hash::DefaultHasher` (`core/flutter/utils.rs:29-43`), whose algorithm the standard library does not fix across releases. Dart stores rooms in a JSON map keyed by that value (`profiles_controller.dart:689-695`) and recomputes the id on load (`models/room.dart:27-28`). `removeRoom` carries a fallback that searches by object identity when key and id differ (`profiles_controller.dart:326-342`).
- **Bridge locks.** `&mut` parameters take the write lock of the opaque wrapper: `start_manager(&mut self)`, `send_chat(&self, &mut ChatMessage)`, `PreparedIdentitySwitch::commit(&mut self)`. A long-running `&self` call such as `audio_test` holds the read lock for its whole duration.
- **Log stream.** `SEND_TO_DART_LOG_STREAM.get_or_init` keeps the first sink for the life of the process (`core/flutter/logging.rs:187-190`), so a hot restart gets no logs. The web build has no Dart log layer (`:205`).
- **Construction side effect.** `ScreenshareConfig::new` spawns a capability probe (`core/types.rs:676-686`).

## 7. Good designs worth copying elsewhere

- **Video lifecycle events.** Every event names its session (`VideoSessionIdentity`), carries the full phase and ends with exactly one terminal event (`core/types.rs:318-325`). The Dart side is 23 lines (`state_controller.dart:375-397`) and has needed no race fix since `de1162c5`. API-01 asks for the same properties for calls.
- **Outcome enums for requests.** `VideoStartOutcome` and `VideoStopOutcome` (`types.rs:303-316`) let Dart switch exhaustively where other calls return a message string.
- **A structured, field-tagged error.** `NetworkConfigUpdateError { field, message }` (`types.rs:979-983`) routes a rejection to its input.
- **Limits fetched from the owner.** `CodecConfig::max_vbr_effort` and `recommended_vbr_effort` (`types.rs:814-824`).
- **The prepared identity switch.** A one-use capability with `commit`, dropped on failure (`core/flutter.rs:38-50`, `profiles_controller.dart:477-497`).
- **Request-scoped cancellation.** `StartOperation` makes a cancelled start a successful no-op (`core/internal.rs:225-230`), and `audio_test` registers at the call so a following `end_call` always finds it (`:490-502`).
- **Bounding what a peer can make the frontend hold.** `ChatBacklog` ends the call (`frontend_events.rs:207-266`) and `log_frontend` truncates (`core/flutter/logging.rs:52-62`).
- **One validator for producer and consumer.** `load_ringtone` checks its result with the function `set_custom_ringtone` uses (`core/player.rs:160-162`).
- **One serial queue for profile work.** `ProfilesController._enqueue` orders storage writes, contact updates and profile switches (`profiles_controller.dart:860-871`).
- **One provider list for every entry point.** `lib/app_providers.dart:12-46`.

## 8. Coverage

### 8.1 Assigned files, read in full

| File | Lines | Fully read |
| --- | --- | --- |
| `rust/telepathy-core/src/lib.rs` | 47 | yes |
| `rust/telepathy-core/src/flutter.rs` | 379 | yes |
| `rust/telepathy-core/src/flutter/callbacks.rs` | 70 | yes |
| `rust/telepathy-core/src/flutter/logging.rs` | 508 | yes |
| `rust/telepathy-core/src/flutter/utils.rs` | 61 | yes |
| `rust/telepathy-core/src/types.rs` | 1,751 | yes |
| `rust/telepathy-core/src/native.rs` | 364 | yes |
| `rust/telepathy-core/src/internal/callbacks.rs` | 39 | yes |
| `rust/telepathy-core/src/internal/frontend_events.rs` | 497 | yes |
| `rust/telepathy-core/src/internal.rs` | 739 | yes |
| `rust/telepathy-core/src/overlay.rs` | 446 | yes |
| `rust/telepathy-core/src/player.rs` | 231 | yes |
| `rust/telepathy-cli/src/callbacks.rs` | 170 | yes |
| `rust/telepathy-cli/src/events.rs` | 151 | yes |
| `lib/main.dart` | 306 | yes |
| `lib/app.dart` | 130 | yes |
| `lib/mock_main.dart` | 88 | yes |
| `lib/app_providers.dart`, `lib/driver_main.dart` | 46, 9 | yes |
| `lib/controllers/audio_devices_controller.dart` | 87 | yes |
| `lib/controllers/audio_settings_controller.dart` | 154 | yes |
| `lib/controllers/chat_controller.dart` | 359 | yes |
| `lib/controllers/chat_input_controller.dart` | 217 | yes |
| `lib/controllers/index.dart`, `interface_controller.dart` | 10, 21 | yes |
| `lib/controllers/network_settings_controller.dart` | 361 | yes |
| `lib/controllers/preferences_controller.dart` | 111 | yes |
| `lib/controllers/profiles_controller.dart` | 1,049 | yes |
| `lib/controllers/state_controller.dart` | 455 | yes |
| `lib/controllers/statistics_controller.dart` | 56 | yes |
| `lib/core/rust_init.dart`, `rust_init_web.dart` | 3, 18 | yes |
| `lib/core/constants/` (4 files) | 40 | yes |
| `lib/core/testing/mock_backend.dart`, `mock_overlay.dart` | 456, 46 | yes |
| `lib/core/utils/` (22 files) | 1,025 | yes |
| `lib/models/` (6 files) | 154 | yes |
| `lib/screens/home/home_page.dart` | 163 | yes |
| `lib/screens/settings/sections/audio_settings.dart` | 606 | yes |
| `lib/screens/settings/sections/networking.dart` | 1,066 | yes |
| `lib/screens/settings/sections/profiles.dart` | 351 | yes |
| `lib/screens/settings/sections/screenshare_settings.dart` | 254 | yes |
| `lib/screens/settings/sections/overlay/overlay_settings.dart`, `overlay_position_widget.dart` | 197, 176 | yes |
| `lib/screens/settings/sections/general.dart`, `lib/screens/settings/logs.dart` | 149, 43 | yes |
| `lib/widgets/call/call_controls.dart` | 428 | yes |
| `lib/widgets/call/call_details_widget.dart`, `room_details_widget.dart` | 137, 202 | yes |
| `lib/widgets/chat/chat_widget.dart`, `message_item.dart` | 233, 88 | yes |
| `lib/widgets/contacts/add_entry_dialog.dart` | 642 | yes |
| `lib/widgets/contacts/call_start_lifecycle.dart` | 52 | yes |
| `lib/widgets/contacts/contact_widget.dart`, `room_widget.dart` | 380, 350 | yes |
| `lib/widgets/contacts/contacts_list.dart`, `sorted_contacts_list.dart` | 247, 105 | yes |

### 8.2 Consulted in part

| File | What I read |
| --- | --- |
| `lib/core/rust/flutter.dart`, `types.dart`, `lib.dart`, `overlay.dart`, `player.dart`, `flutter/*.dart` | signatures |
| `lib/core/rust/frb_generated.dart` | callback encoders around `:3914-3950` |
| `rust/telepathy-core/src/frb_generated.rs` | list of the 119 wire functions, the lock mode of `start_manager` |
| `core/internal/session/negotiation/incoming.rs` | `:100-470` |
| `core/internal/media/statistics.rs` | `:1-160` |
| `core/internal/media/controls.rs` | `:1-140` |
| `core/internal/call/slot.rs` | `:1-80` and the list of public members |
| `core/internal/call/chat.rs` | `:1-60, 95-150` |
| `core/internal/call/controller/mod.rs` | `:150-232, 455-500` |
| `core/internal/video/call/mod.rs` | `:1-110` |
| `core/internal/directory/prompts.rs` | member list by `rg` |
| `core/internal/room/mod.rs`, `runtime/mod.rs`, `runtime/endpoint.rs`, `session/connect.rs` | `:28-130`, `:1-70`, `:25-70`, `:262-310` |
| `rust/telepathy-cli/src/runner.rs` | `:56-200, 486-512, 575-600` |
| `test/support/scripted_backend.dart`, `fake_contact.dart`, `test/core/frontend_callbacks_test.dart` | first 140, 50 and 80 lines |
| `docs/CONCEPTS.md`, 14 files in `docs/solutions/`, `flutter-ux.md`, `flutter-2.md`, `facade.md`, the README tables of both race audits, SEC-009, SEC-027, SEC-050, SEC-051, the actors plan (by `rg`) | as cited |

### 8.3 Not checked

- Nothing was compiled or run. The three interleavings in API-02 and API-03 and the two wrong lookups in API-06 are derived from the source.
- `tests/core_integration_test/frontend/parked_callbacks.rs` and `stalled_frontend.rs` were not read, so the test cost of API-03 is an estimate.
- `core/internal/call/slot.rs` and `directory/prompts.rs` were not read in full. API-01 and API-02 depend on their owners confirming that the slot and the prompt registry can carry the proposed data.
- Windows-only overlay code (`core/overlay/windows.rs`, `color.rs`) and the browser system tests were not read.
- Whether the Dart event loop can order a tap before the completion of `cancel.notified()` in practice (API-02) needs a widget test with a held future.
