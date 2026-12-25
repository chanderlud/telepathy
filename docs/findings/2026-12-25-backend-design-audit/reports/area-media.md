# MEDIA backend design audit

Base: 614213e112249e745e9cad232b945c98f28834e8 on codex/backend-design-audit.

I read every assigned source line and all 3,386 bytes of the three embedded codec probes. I traced Rust, CLI, generated FRB call sites, handwritten Dart callers, cfg gates, tests, relevant findings and solutions, and git history. CodeGraph reported its index current. I made no source changes and ran no builds or tests, as required by the brief.

## How the subsystem works now

| Area | Mutable state, execution, and communication | Teardown |
| --- | --- | --- |
| Shared audio | AudioControls is handle-wide. It mixes call-setup preferences (device IDs, denoise/model, codec, efficiency) with live real-time controls (mute, deafen, RMS and gains), volume caches, ringtone state, statistics ordering, and the audio-test registration. Device IDs use Tokio mutexes, the model uses a Tokio RwLock, volumes and the test registration use std mutexes, and sample-time controls use Relaxed atomics. | Most preferences have next-call or next-stream semantics. AudioTestRegistration is the exception with explicit ownership: its Drop removes only the matching registration. |
| Direct audio | EarlyCallState carries peer and negotiated AudioHeaders. CallAudio owns one input and output device helper, an unbounded stream-error receiver, loss and sequence atomics, a cancellation token, two optional network JoinHandles, and a statistics JoinHandle. Unbounded kanal channels join device processors to audio_input/audio_output. | run_direct_call closes call admission, shuts down video, then CallAudio::stop cancels and joins network workers and statistics before dropping device streams. The exact call-slot generation is released afterwards, then CallEnded is emitted through FrontendEvents. |
| Rooms | RoomController has a different one-input/N-output owner, RoomWorkers. DynamicConnection fans one sequence space out to live connections. RoomConnectionRegistry holds pending and removed Connections in separate mutexes; removed Connections are tombstones that prevent stable_id address reuse. Each output has a child cancellation token and JoinHandle. | stop_io cancels all I/O. Bounded joins classify peer-local failures separately from panics, with native-only abort support. Room state and its slot are finished before the statistics join. Output devices leave with their RoomConnection entries. |
| Statistics and overlay statistics | Each call gets StatisticsCollectorState atomics. Each collector also gets a watch channel and detached forwarder that awaits the frontend post. Handle-wide StatisticsPosts adds a SeqCst turn counter and Tokio posting mutex so an older forwarder cannot post after a newer collector starts. Collectors also write process-global overlay LATENCY, LOSS, and CONNECTED atomics. | Cancellation stops the collector independently of a parked post and queues a final zero sample. The forwarder is not joined. StatisticsPosts prevents stale cross-call ordering, but a parked older post holds the mutex needed by the newer forwarder. |
| Video session and call coordination | SessionState owns Arc<VideoSessions>. Its Tokio-mutex map is keyed by session ID and admits one session per role and source. A session has Offering, Starting, Installed, Active, or Stopping phase, a cancellation token, and, while stopping, a terminal event plus joined token. CallVideo borrows the table, ScreenshareConfig, and Iroh Connection. It owns a bounded command receiver with oneshot replies, a map of local pending offers, one boxed playback-preparation future, inbound stream routing, and an unbounded worker-ended channel. | stop claims under the table lock, cancels, and awaits joined. A detached supervisor owns a second spawned worker and calls worker_joined even if the original stop waiter disappears. Terminal is published once and the role/source stays occupied until then. CallVideo::shut_down stops pending offers and then calls stop_all. SessionState::teardown independently calls stop_all. |
| Video transport and platform | InboundStreams has a waiting-ID map, oneshot routes, and FuturesUnordered preamble reads bounded to four. Transport and the FFmpeg child share the session cancellation token and startup oneshot. platform/mod.rs statically selects desktop_ffmpeg on Windows/macOS/Linux and unsupported elsewhere. Only Windows capture is implemented; desktop receive uses ffplay. CapabilityCache holds its mutex across probing. | The worker continues polling after cancellation so transport and process cleanup finish before joined is signaled. desktop_ffmpeg uses kill_on_drop plus finish, which closes the pipe, waits briefly for a clean child, or kills and reaps it. |
| Video and overlay observation | Each peer session spawns session_video, an independent task draining an unbounded lifecycle channel and awaiting video_lifecycle inline. Overlay has per-instance geometry/style atomics and Notifies, process-global style/statistic atomics, an immortal async controller, and a detached Win32 window thread. | Video event delivery ends only after its current callback and channel closure. Overlay has no explicit controller/thread teardown. Disable sends WM_CLOSE but does not join, and enable can await a new window concurrently with disable. |
| Sound playback | SoundPlayer and FlutterSoundHandle are thin FRB wrappers around telepathy-audio. load_ringtone bounds both metadata length and actual bytes read, converts in memory, and validates the resulting SEA through the same check used when setting a ringtone. | Playback cancellation belongs to telepathy-audio. The core adds no second player lifecycle. |

The video layer is wider than the shipping media model in a deliberate way: VideoSource has only Display, VideoMediaFormat has only MpegTs, and the two adapters are desktop FFmpeg and unsupported. The stable envelope, role/source-aware table, and static adapter selection still serve documented mixed-version and crossed-share requirements. The unnecessary local generalization is smaller: one pending local display offer is stored in a HashMap and scanned for its earliest deadline.

## Findings

### MEDIA-01: Video stop blocks every other call-control path while the worker joins

- Kind: bug class
- Evidence: rust/telepathy-core/src/internal/video/call/mod.rs:350 awaits sessions.stop before enqueueing Stop; rust/telepathy-core/src/internal/video/mod.rs:310 shows that stop awaits joined.cancelled; rust/telepathy-core/src/internal/call/controller/mod.rs:395 places video.apply in the same select loop as hang-up, session teardown, chat, and protocol reads. desktop_ffmpeg.rs:394 can wait or kill/reap a child during that join. docs/findings/2026-12-01-core-race-hunt/video_transport.md:120 records this as video_transport-1, assessed real and left open.
- Cost today: user Stop -> controller enters sessions.stop -> FFmpeg or transport teardown is slow -> Goodbye, end_call, stop_session, stream errors, chat, and controls for the opposite-direction share all wait. This is a whole controller-starvation class, and its duration is controlled by process and I/O cleanup rather than by the call protocol.
- Proposal: split VideoSessions into begin_stop and completion. begin_stop performs the existing claim under the lock and returns a StopClaim containing first-stop status and a cloneable joined token, without awaiting it. Existing stop/stop_all remain joining wrappers for session and call teardown. CallVideo uses begin_stop, enqueues the peer Stop immediately, and registers a small completion future that produces VideoAction::StopJoined after the supervisor signals joined. That action completes the public oneshot with Stopped. Dropping CallVideo drops pending reply senders, preserving the current NotFound fallback.
- Invariants to keep: the first stop reason wins; one Terminal is emitted only after transport and FFmpeg have finished; role/source remains occupied until then; stale launches cannot adopt an ID; stop_video_source still returns Stopped only after joined teardown; all stop callers wait on the same supervisor-owned completion.
- Bug classes closed: call-controller starvation during local video stop, delayed peer Stop, and teardown-responsive behavior depending on FFmpeg scheduling.
- Size: remove roughly 10–20 lines by separating claim from wait, and add 45–75 for StopClaim, pending completions, and tests. Net addition about 30–55 lines in internal/video/mod.rs, internal/video/call/mod.rs, and call/tests.rs.
- Risk: medium. Wire and FRB shapes stay unchanged. Peer Stop is intentionally sent earlier, while the public result retains its joined meaning.
- Verification: retain concurrent_stops_wait_for_one_join_and_emit_once and cancelling_the_first_stop_waiter_still_releases_the_session_after_join. Add a gated-worker CallVideo test that stops, observes the outbound Stop and continued call-loop actions before release, then releases the worker and checks the API result and one Terminal. No device or FFmpeg is needed.
- Confidence: high. The blocking path and open finding are explicit. A prototype would confirm the cleanest completion representation.

### MEDIA-02: Per-call statistics forwarders need cross-call turns and a mutex

- Kind: redundancy
- Evidence: rust/telepathy-core/src/internal/media/statistics.rs:18 defines StatisticsPosts with latest_turn and posting; statistics.rs:64 creates a watch channel and spawns a forwarder for every collector; statistics.rs:125 awaits posts serially. Direct calls pass it at media/call_audio.rs:89 and rooms at internal/room/controller.rs:220. Commit 52ee9bbc added 177 lines around this ordering rule after an old call's zero sample reset a new call's meters.
- Cost today: there are two levels of forwarding state per call plus handle-wide ordering state. If call A's frontend post parks while holding posting, call B takes a newer turn and then blocks acquiring posting at statistics.rs:48. B's statistics remain frozen until A answers, even though B's resource teardown remains responsive. The newer-turn check occurs only after that wait.
- Proposal: introduce one handle-owned StatisticsReporter with one watch::Sender<Statistics> and one lazily started forwarder. Inject a clone into direct and room collectors instead of a callback and StatisticsPosts. Every collector publishes levels and its final zero to the shared sender. The single forwarder serially awaits post and always uses borrow_and_update for the newest value. Lazy start preserves synchronous handle construction without an async runtime.
- Invariants to keep: no resource owner awaits the frontend; a stalled post skips intermediate levels; one in-flight post per handle; an idle final zero eventually posts; an old zero can never land after a newer sample. One forwarder reading one latest-value slot enforces the last invariant.
- Bug classes closed: stale cross-call statistics, cross-call starvation behind the posting mutex, and divergence between direct and room forwarding policy.
- Size: delete 55–75 production lines for StatisticsPosts and per-call forwarding, add 30–50 for StatisticsReporter, and simplify call_audio.rs and room/controller.rs. Replace the roughly 80-line ordering test with shared-reporter cases. Estimated total net removal 20–60 lines across statistics.rs, controls.rs, call_audio.rs, room/controller.rs, and handle construction.
- Risk: low. FRB and callback shape are unchanged. Cross-call coalescing is the intended level semantics.
- Verification: adapt an_ended_call_never_posts_after_the_next_call_starts to the shared reporter, including a parked old post followed by several new-call samples and an idle zero. Run the existing parked-statistics teardown and frontend stress tests. These tests need only fake callbacks and controlled Tokio time.
- Confidence: high. The single-writer/single-reader ordering argument covers the interleaving that motivated 52ee9bbc.

### MEDIA-03: Negotiation and stream construction read different audio configurations

- Kind: bug class
- Evidence: rust/telepathy-core/src/internal/media/audio.rs:225 reads denoise, input_device, and codec fields to construct the local AudioHeader. The later setup_input reads input_device again at audio.rs:109 and denoise/model again at audio.rs:146. Public setters can change these concurrently at internal.rs:649 and internal.rs:675. docs/findings/2026-12-18-network-race-audit/audio.md:217 already notes the advertised/opened device-rate divergence.
- Cost today: set_input_device between setup_call and start_call_audio can advertise device A's rate and open device B. Enabling denoise in that window can advertise a non-48 kHz device rate and then enable a processor whose documented requirement is 48 kHz. Similar tearing applies to the selected model and codec effort. The header cannot be renegotiated mid-call.
- Proposal: add AudioSetupSnapshot containing the input device, denoise flag and model, and codec values used for a call. AudioControls::call_snapshot reads the setup-scoped state once; EarlyCallState owns that snapshot beside its local/remote headers. setup_input consumes the same snapshot, while the negotiated codec_options still combine local and remote preferences. Move setup preferences that must change as a unit into one RwLock<AudioSetupConfig>. Keep output-device timing explicit for direct calls versus later room-member outputs.
- Invariants to keep: denoise changes affect the next call; live mute, deafen, RMS threshold, input gain, output gains, and statistics pause continue affecting open streams; web microphone ownership remains in the exact call-slot generation; remote codec negotiation keeps its current OR/min rules.
- Bug classes closed: negotiated-format/device mismatch and mixed denoise/model/codec setup. The snapshot is limited to setup-scoped values because live sample-time flags have independent semantics and the audio-test Notify is an ownership token.
- Size: remove 20–35 lines of repeated field reads, add 45–75 for the snapshot, setter grouping, and tests. Net addition about 20–45 lines in media/controls.rs, media/audio.rs, media/call_audio.rs, and internal.rs.
- Risk: medium. FRB setter shapes remain unchanged, and this enforces their intended next-call behavior. The wire header becomes consistent with the actual input, which can change behavior only in the racy case.
- Verification: use the existing mock AudioHost with two input rates and a gate between setup_call and start_call_audio. Race device, denoise, and model setters and assert that the advertised header and builder configuration always come from one snapshot. Run direct, room, audio-test, and web microphone suites.
- Confidence: high for the reachable mismatch, medium for the exact grouping of output-device preferences.

### MEDIA-04: Overlay state and native resources have independent, unowned lifetimes

- Kind: bug class
- Evidence: rust/telepathy-core/src/overlay.rs:45 defines global style/statistics while overlay.rs:56 duplicates style and geometry per instance. Setters write both at overlay.rs:318. The controller is spawned without a handle at overlay.rs:137, and the Win32 thread is detached at overlay.rs:173. enable awaits a new HWND at overlay.rs:363 while disable independently closes the old one at overlay.rs:393. overlay/error.rs:1 suppresses dead code on every target although its real variants are Windows-only. windows.rs:164 has early returns after acquiring GDI/GDI+ resources, with cleanup only on the normal path at windows.rs:284.
- Cost today: one Overlay instance can change another's drawing style, its per-instance style fields are write-only after construction, and its controller retains the instance forever. An enable/disable race can install a window after disable has completed. Repeated construction or failure can accumulate tasks, threads, and native handles. Production creates one Overlay in lib/main.dart:94, so an explicit owned lifecycle fits the actual use.
- Proposal: consolidate each Overlay behind Arc<OverlayState> containing geometry, style, statistics, and a serialized lifecycle. Pass that state to the Win32 window procedure through CreateWindowExW/GWLP_USERDATA instead of process globals. Store controller and window JoinHandles in an OverlayWindow owner. Serialize enable/disable, cancel the controller, post WM_CLOSE, and join both during explicit shutdown from TelepathyHandle; Drop still signals cancellation for abandoned handles. Replace per-field geometry/style reads with short-lived snapshots, move overlay statistics updates onto this state, and use small RAII guards for native drawing handles. cfg(windows) the error module too.
- Invariants to keep: show/hide and setting methods remain cheap; drawing coalesces frequent changes; direct and room controllers report the same statistics; non-Windows remains a no-op; Dart's existing await disable() flow continues to work after FRB regeneration.
- Bug classes closed: cross-instance style corruption, immortal per-instance controllers, enable/disable overlap, window-after-disable, and native-handle leaks on drawing errors.
- Size: remove 45–70 lines of duplicated/global state and cfg suppression, add 90–160 for owned lifecycle, state passing, and native guards. Net addition 30–90 lines across overlay.rs, overlay/windows.rs, overlay/error.rs, statistics/call/room plumbing, and shutdown. This adds code to make native ownership reliable.
- Risk: medium. No network or storage compatibility impact. FRB regeneration is required for lifecycle changes, and Win32 state-pointer lifetime needs careful review.
- Verification: add target-independent tests for geometry/style snapshots and lifecycle transitions. On Windows, repeatedly enable, disable, show, hide, move, recolor, and shut down while checking that each window thread exits and no handle remains. Current tests cover Dart settings only, not native ownership. I could not exercise Win32 here.
- Confidence: medium. The duplicate state and missing ownership are certain; the exact Win32 state-passing implementation needs platform validation.

### MEDIA-05: Video lifecycle delivery duplicates the frontend dispatcher per peer

- Kind: redundancy
- Evidence: rust/telepathy-core/src/internal/video/call/mod.rs:38 spawns session_video with an unbounded channel and inline await for every peer. VideoSessions stores the sender at internal/video/mod.rs:109 and publishes at mod.rs:143. session/bootstrap.rs:73 constructs this per SessionState. By contrast, internal/frontend_events.rs:59 owns one invocation-ordered dispatcher and already handles every other call/session observation.
- Cost today: each peer has another task, queue, callback ordering domain, and shutdown lifetime. A permanently parked video callback strands that task even after its SessionState and workers are gone. Terminal delivery is not invocation-ordered with CallEnded, the gap recorded as video_transport-2. Current Dart terminal handling makes that particular ordering gap benign, so the main value is removing parallel observer machinery.
- Proposal: add Observation::Video(VideoLifecycleEvent) to FrontendEvents and give VideoSessions the existing dispatcher handle. publish becomes a synchronous emit, and session_video plus its channel disappear. Coalesce only unanswered nonterminal phases per VideoSessionIdentity, as the dispatcher already does for session statuses; always emit Terminal and retain exactly-once table semantics.
- Invariants to keep: per-session emission order, exactly one table-generated Terminal, no resource owner awaiting Dart, late events unable to recreate cleared Dart state, and terminal failure/rejection reasons reaching the UI.
- Bug classes closed: accumulation of blocked per-peer forwarder tasks and cross-dispatcher invocation inversion. Nonterminal coalescing bounds stale phase retention per live session; terminal observations still follow the frontend backpressure policy used by call states.
- Size: remove 35–55 lines from video/call/mod.rs and constructor/test plumbing, add 20–40 for the observation variant and phase supersession. Expected net removal 0–30 lines in video/mod.rs, video/call/mod.rs, frontend_events.rs, session/bootstrap.rs, and tests.
- Risk: low. FRB event shape and Dart state handling are unchanged. Invocation order across observation kinds becomes stronger.
- Verification: reuse Dart stale-event and terminal-deduplication tests. Add Rust coverage with a parked video callback across session replacement and shutdown, and assert that terminal invocation precedes the subsequent CallEnded invocation. Drive VideoSessions with gated futures rather than FFmpeg.
- Confidence: medium-high. The ownership simplification is direct, while nonterminal supersession needs review against future UI that might depend on every phase.

### MEDIA-06: iOS audio activation is acquired before its teardown owner exists

- Kind: bug class
- Evidence: rust/telepathy-core/src/internal/media/call_audio.rs:59 configures the iOS session before fallible setup_input and setup_output. Deactivation exists only in CallAudio::stop at call_audio.rs:173, which is unreachable when either setup returns Err and no CallAudio is constructed. Rooms duplicate the cfg calls at internal/room/controller.rs:131 and controller.rs:616.
- Cost today: any direct-call input or output open/build failure on iOS can leave AVAudioSession active with PlayAndRecord routing after the call has failed. Future construction or teardown branches can repeat the same omission because cfg calls are distributed between two controllers.
- Proposal: add a PlatformAudioSession guard in media/audio.rs with cfg-isolated activate/deactivate behavior. Construct it before fallible device setup and store it in CallAudio or RoomWorkers. Drop deactivates as the fallback on construction errors and abandoned paths; explicit stop/cleanup can drop it at the current deactivation point. Non-iOS builds get a zero-sized guard.
- Invariants to keep: one activation per direct call, room, or audio test; normal deactivation timing; no microphone ownership change on web; room bounded-join behavior; no Objective-C calls outside media/audio.rs.
- Bug classes closed: active iOS audio sessions after setup failure and future early-return paths that forget deactivation.
- Size: remove 12–20 lines of duplicated cfg call sites and add 25–45 for the guard and owner fields. Net addition about 10–30 lines in media/audio.rs, media/call_audio.rs, and room/controller.rs.
- Risk: medium. There is no wire or FRB change. Drop ordering on iOS must preserve current stream/session behavior.
- Verification: run all existing setup-failure tests and add an owner-drop test around the guard's state. Check an iOS target build and validate route activation after forced input/output failures on a device or simulator. Those runtime surfaces were unavailable here.
- Confidence: high for the missed error path, medium for deactivation-order effects.

### MEDIA-07: Playback process cleanup cannot be tested through the same command seam as capture

- Kind: testability
- Evidence: rust/telepathy-core/src/internal/video/platform/mod.rs:369 contains FFmpeg-only forwarding helpers under desktop cfg, and the usage search found callers only in desktop_ffmpeg.rs. Capture accepts an injectable Result<Command> at desktop_ffmpeg.rs:442, but playback constructs and spawns ffplay internally at desktop_ffmpeg.rs:490. Both directions duplicate startup/cancellation/finish structure at desktop_ffmpeg.rs:442 and desktop_ffmpeg.rs:478. embedded_probe_frames_decode_with_software_decoders silently succeeds without FFmpeg at desktop_ffmpeg.rs:600.
- Cost today: capture has useful shell-command tests for media forwarding and late process failure, while equivalent playback exit, blocked-stdin, cancellation, and reap behavior requires an installed ffplay. The parent platform module still carries target-specific pipe code despite otherwise being the adapter seam. The silent probe return can leave CI with no actual sample-decoding evidence.
- Proposal: move forwarding helpers and their tests into desktop_ffmpeg.rs. Add a symmetric playback(Result<Command>, ...) inner function used by run_receiver, reusing finish and require_media under the existing process owner. Keep transport's stream cleanup and VideoSessions' joined supervisor as the single outer lifetime. Make real decoder-sample validation an explicit environment-gated integration test or required CI job, so absence is visible.
- Invariants to keep: first successfully transferred media byte reports Ready; cancellation continues through pipe close and child reap; late nonzero exit remains an error after Ready; complete writes and frame limits stay intact; unsupported targets retain typed unavailability; hardware decoders still require a real sample decode.
- Bug classes closed: platform-specific cleanup regressions hidden by missing ffplay and accidental CI passes with zero decoder probes. The existing shared cancellation/joined lifetime already provides the required cross-layer ownership.
- Size: move roughly 100–140 lines from platform/mod.rs to desktop_ffmpeg.rs, remove 10–20 wrapper/import lines, and add 60–100 lines of playback process tests. Production net change is about 5–20 fewer lines; test coverage grows.
- Risk: low. No wire, storage, or FRB change. Command construction remains production-identical.
- Verification: use Unix shell commands to test playback first-byte readiness, early nonzero exit, blocked input cancellation, and child reaping without FFmpeg. Keep existing command-argument tests and real Iroh transport tests. Run explicit sample probes where FFmpeg and hardware are available.
- Confidence: high. Capture already demonstrates the command-injection pattern and the helper usage is confined to this adapter.

### MEDIA-08: One pending display offer is represented as a map and stopped twice

- Kind: over-engineering
- Evidence: rust/telepathy-core/src/types.rs:244 has only VideoSource::Display. VideoSessions::start_local refuses a second sender for that source at internal/video/mod.rs:179, so CallVideo.offers at internal/video/call/mod.rs:164 can contain at most one entry. next_action scans that map for the minimum deadline at call/mod.rs:235. shut_down stops each map entry at call/mod.rs:216 immediately before stop_all performs the same claims at call/mod.rs:221.
- Cost today: the extra map, session-ID lookup, minimum-deadline scan, and duplicate shutdown loop imply arbitrary concurrent local sources that the rest of the implementation does not admit. Offer/table consistency already needs a defensive branch at call/mod.rs:398.
- Proposal: make PendingOffer own its session_id and store Option<PendingOffer> in CallVideo. Compute expiry directly from that option and remove the separate shutdown loop, relying on stop_all for every table entry. Keep VideoSessions' ID-keyed table, VideoEnvelope, source/role wire fields, and crossed sender/receiver sessions.
- Invariants to keep: one local offer per source, crossed display offers, one startup deadline, rejection/expiry affecting only Offering, and every unanswered offer ending during call teardown.
- Bug classes closed: duplicate pending-offer shutdown paths. The table's identity checks continue protecting against stale peer controls.
- Size: remove 25–35 lines and add 8–15 for the option-based pending offer, a net reduction of about 12–25 lines in internal/video/call/mod.rs and its tests.
- Risk: low. No wire, storage, FRB, or Dart API change.
- Verification: existing unanswered_offer_expires_and_tells_the_peer and call_end_abandons_playback_preparation_and_ends_unanswered_offers cover the main behavior. Add a second-start AlreadyActive assertion if the current suite does not retain one. All use in-memory state and Iroh, not devices.
- Confidence: high. Single-source admission proves the map's cardinality.

## Considered and rejected

- Collapsing VideoEnvelope, VideoSource, VideoMediaFormat, or the FRB API to screenshare-only fields. The envelope prevents unknown optional video bodies from ending audio calls, and the table permits crossed shares. Removing these would discard documented compatibility for little savings. MEDIA-08 takes the smaller local cleanup instead.
- Replacing direct CallAudio and room RoomWorkers with one general one-input/N-output media graph. Rooms have membership, per-peer cancellation, stable-id tombstones, and bounded join classification that direct calls do not need. AudioDevices, audio_input/audio_output, and statistics already share the useful implementation. MEDIA-02 and MEDIA-06 remove duplication without adding a broader abstraction.
- Making all AudioControls one atomic configuration value. Mute, deafen, levels, pause, and live gains have independent update times and are read on real-time threads; audio-test notification is ownership. Only setup-scoped values need a coherent snapshot, as in MEDIA-03.
- Removing the video supervisor's nested worker spawn or the joined token. The supervisor retains terminal ownership when stop waiters vanish, and awaiting the inner JoinHandle converts worker failure into VideoTerminalReason::Failed. A one-task rewrite must preserve both panic containment and cancellation-safe cleanup; it is not an automatic simplification.
- Deleting RoomConnectionRegistry tombstones or keying only by peer. The retained Connection prevents stable_id address reuse until the uplink applies removal, closing the documented ABA class. Combining pending and removed under one mutex with one drain operation would be a reasonable small follow-up, but it does not justify changing the identity model.
- Removing Device::DirectShow, AVFoundation, or X11Grab solely because capture_input does not implement them. They are persisted/decoded configuration values, and the capability probe plus prepare_sender rejects unavailable paths before launch. Removal needs a storage migration and offers less value than the process/test-seam cleanup.
- Dropping lazy_static and inlining build.rs::add_lib as standalone changes. lazy_static has only the overlay use and can become std::sync::LazyLock during MEDIA-04. add_lib has one Android call and could lose about ten lines, but that is mechanical churn with no ownership or testability benefit.
- Replacing the thin SoundPlayer wrappers or moving ringtone validation back into Dart. The Rust wrapper already delegates playback and the core integration tests cover conversion and validation without opening an output device.

## Cross-subsystem observations

- VideoCapabilities duplicates directional availability and lists at types.rs:339. The current constructors use Available plus an empty list to distinguish a working runtime with no usable source from a failed probe, so simply merging those states would lose information. A future FRB revision could use directional Result<Vec<...>, VideoUnavailable> while preserving that distinction.
- Dart's _videoSessions map and identity checks at lib/controllers/state_controller.dart:371 are necessary stale-event defenses. The generic source filter and list scans are small compared with the protocol compatibility they support.
- The highest-value additional zero-device audio tests are deterministic AudioJitterBuffer cases. insert_audio and pop_due already accept an Instant at connections.rs:291 and connections.rs:347, so reordering, duplicate/loss accounting, u32 wraparound, large gaps, talkspurt restart, and keepalive floors can be tested with controlled time. The current three tests at connections.rs:552 cover only keepalive floors.
- RoomConnectionRegistry's pending and removed vectors could share one mutex and one atomic drain_changes result. Any such cleanup must preserve drain ordering and hold tombstones until the active connection list has applied them.
- No Windows overlay, iOS AVAudioSession, macOS capture, hardware decoder, or real FFmpeg/ffplay behavior was executed. All assigned source areas were examined; these are the remaining environment-dependent verification gaps.

## Good designs worth copying elsewhere

- VideoSessions::claim and its supervisor keep role/source occupied through joined teardown, preserve the first terminal reason, and survive cancelled stop waiters. The tests exercise these races with gated futures rather than devices.
- VideoEnvelope keeps session ID, revision, and opens_session readable when the body is unknown. InboundStreams routes by ID so a late stream cannot poison a reused logical session.
- AudioTestRegistration clears only its own Arc-identical registration on Drop. This is a compact example of ownership tied to the exact operation rather than a broad reset.
- Static adapter selection at platform/mod.rs:17 gives unsupported targets the same typed API without a runtime registry or speculative dynamic dispatch.
- CallAudio's normal stop path gives one owner the network handles, cancellation token, statistics handle, and device helpers. The iOS construction guard should extend this ownership to acquisition failure.
- load_ringtone checks both metadata and the actual bounded read, then validates the converted bytes through check_ringtone. Its core integration tests use temporary files and need no audio hardware.

## Coverage

Line counts are from wc -l at the audited commit. Binary probes were inspected in full with xxd and their sizes/hashes recorded.

| File | Lines | Fully read |
| --- | ---: | --- |
| rust/telepathy-core/src/internal/media/audio.rs | 506 | yes |
| rust/telepathy-core/src/internal/media/call_audio.rs | 182 | yes |
| rust/telepathy-core/src/internal/media/connections.rs | 584 | yes |
| rust/telepathy-core/src/internal/media/controls.rs | 333 | yes |
| rust/telepathy-core/src/internal/media/mod.rs | 67 | yes |
| rust/telepathy-core/src/internal/media/statistics.rs | 269 | yes |
| rust/telepathy-core/src/internal/video/call/mod.rs | 591 | yes |
| rust/telepathy-core/src/internal/video/call/tests.rs | 686 | yes |
| rust/telepathy-core/src/internal/video/mod.rs | 682 | yes |
| rust/telepathy-core/src/internal/video/platform/desktop_ffmpeg.rs | 932 | yes |
| rust/telepathy-core/src/internal/video/platform/mod.rs | 785 | yes |
| rust/telepathy-core/src/internal/video/platform/unsupported.rs | 56 | yes |
| rust/telepathy-core/src/internal/video/platform/samples/probe.h264 | 0 lines / 851 bytes | yes, binary |
| rust/telepathy-core/src/internal/video/platform/samples/probe.hevc | 1 line / 2,444 bytes | yes, binary |
| rust/telepathy-core/src/internal/video/platform/samples/probe.ivf | 1 line / 91 bytes | yes, binary |
| rust/telepathy-core/src/internal/video/tests.rs | 478 | yes |
| rust/telepathy-core/src/internal/video/transport/mod.rs | 261 | yes |
| rust/telepathy-core/src/internal/video/transport/tests.rs | 364 | yes |
| rust/telepathy-core/src/overlay.rs | 446 | yes |
| rust/telepathy-core/src/overlay/color.rs | 56 | yes |
| rust/telepathy-core/src/overlay/error.rs | 49 | yes |
| rust/telepathy-core/src/overlay/windows.rs | 344 | yes |
| rust/telepathy-core/src/player.rs | 231 | yes |
| rust/telepathy-core/build.rs | 24 | yes |
| rust/telepathy-core/Cargo.toml | 78 | yes |

Assigned text total: 8,004 lines, plus three binary probes totaling 3,386 bytes.
