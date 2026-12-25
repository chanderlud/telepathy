# Independent verification of the media design audit

Audited source: /home/coder/workspaces/telepathy-worktrees/backend-design-audit at 614213e1.
Reviewed report: /home/coder/.quarantine/backend-design-audit/phase1/media.md.

## Method

I opened every source and documentation citation in all eight findings, read every assigned source line, inspected the three binary probes in full, traced callers with CodeGraph and rg, and checked relevant history and recorded findings. I used the video-sessions skill and its three referenced architecture solutions as design constraints. I made no source changes and ran no builds or tests, as required by the brief.

The verdict applies to the finding and proposal as written. A supporting citation does not by itself prove a proposed redesign or its size estimate.

## Independent subsystem reading

There are two high-level audio owners. Direct calls and audio tests use CallAudio, with one input, one output, two optional network workers, and one statistics worker. Rooms use RoomController and RoomWorkers, with one input, a dynamic fan-out uplink, and one output worker per member connection. Both paths already share AudioDevices, setup_input/setup_output, audio_input/audio_output, AudioJitterBuffer, and statistics_collector. Audio-test loopback reuses CallAudio. A general media graph would add an abstraction over genuinely different membership and teardown policy. The shared sample queues and platform-session ownership are the useful consolidation points.

AudioControls is handle-wide. EarlyCallState carries negotiated headers but not the device, denoise model, or codec effort used later to open input. Direct teardown joins statistics before releasing the call slot. Room cleanup releases its room generation and call slot before joining statistics. This distinction matters for MEDIAX-01.

VideoSessions owns the per-peer ID table and role/source admission. Its supervisor owns worker joining and exactly-once Terminal publication. CallVideo owns commands, one pending local display offer, one remote playback preparation, startup deadlines, and inbound stream routing. InboundStreams owns pending preambles. The selected desktop adapter owns FFmpeg or ffplay processes. Transport and table workers are joined through the session cancellation and joined tokens.

There is exactly one VideoSource, Display, and two roles, Sender and Receiver. There are three codecs inside one MpegTs format. Windows, macOS, and Linux select the same desktop_ffmpeg module at compile time, while other targets select unsupported. Only Windows capture command construction is implemented. The role distinction is required for crossed shares. Source and format fields, the stable envelope, and revisioned bodies provide the documented mixed-version failure isolation. The static adapter avoids a runtime registry. I found no smaller wire model that preserves these requirements.

Most video logic is already testable without FFmpeg. video/tests.rs installs gated arbitrary workers. call/tests.rs uses real Iroh pairs and can also install a gated table worker directly. transport/tests.rs covers preambles, routing, cancellation before platform startup, and close codes with duplex or real streams. The uncovered portion begins when transport calls platform::run_sender/run_receiver and when CallVideo::launch hard-wires those functions. MEDIA-07 addresses the process boundary. A new fake transport stack would duplicate coverage rather than close the main gap.

## Verification of MEDIA-01: Video stop blocks every other call-control path while the worker joins

- Verdict: confirmed with changes.
- Citation check: call/mod.rs:350-363 supports the local Stop await before enqueue. video/mod.rs:310-329 supports waiting on joined.cancelled. call/controller/mod.rs:395-440 supports video.apply running inside the single controller select loop. desktop_ffmpeg.rs:394-413 supports waiting, killing, and reaping during finish. video_transport.md:120 and its detailed assessment support the same mechanism, but explicitly classify it as suspected and unreproduced. The code confirms the mechanism independently.
- Break attempt: the proposal fixes only VideoCommand::Stop. receive also awaits sessions.stop for remote Stop at call/mod.rs:418-428 and for an unreadable control at 379-387. Those paths can starve the same controller. The claim that call-controller starvation is closed is therefore too broad unless non-final stop claims are used there too. Final shut_down and SessionState::teardown should retain joining behavior required by the skill.
- Ordering constraint: the joined token may already be cancelled before completion registration. The completion path must still answer the public oneshot and must not emit a second Terminal. The existing supervisor remains the sole table-completion owner.
- Size recount: separating claim from wait moves code rather than inherently deleting 10-20 lines. The new action, pending replies, and race tests are mostly additive. Estimate 35-80 net added lines across video/mod.rs, video/call/mod.rs, and tests, with wider coverage if remote Stop is included.
- Smaller version: expose a non-awaiting claim and let CallVideo enqueue Stop immediately. Keep one completion registry for public stop replies. Do not alter the supervisor, terminal ownership, or teardown wrappers. Add one gated-worker test that covers both local and remote stop paths. No FFmpeg is needed.

## Verification of MEDIA-02: Per-call statistics forwarders need cross-call turns and a mutex

- Verdict: wrong as proposed.
- Citation check: statistics.rs:18-55, 64-74, and 125-139 accurately describe turns, per-collector watch channels, detached forwarders, and serialized posts. call_audio.rs:89-97 and room/controller.rs:220-227 confirm both callers. Commit 52ee9bbc did add 177 lines in statistics.rs and 178 lines overall, motivated by the stale final zero. The report's current-code and history citations support its premises.
- Counterexample to the proposal: collector A begins, collector B begins and publishes latency 42, then A sends its final default sample into the shared watch sender. The single forwarder can post that zero after 42. Multiple collectors are writers, so one latest-value slot does not enforce the claimed stale-zero invariant. A generation tagged sample and stale-writer suppression are required.
- Counterexample to starvation closure: the proposed single forwarder still awaits callback.post serially. If A's post never returns, B has no forwarder that can post. Moving the wait from StatisticsPosts::posting into one forwarder does not close cross-call starvation. A design that permits newer invocations must also abandon or supersede older unanswered callbacks, as FrontendEvents does.
- Size recount: removing 55-75 existing production lines is plausible. The proposed reporter needs another 15-30 lines for generation and atomic publication beyond the estimated 30-50, plus tests for the counterexample. Expect roughly 20 removed to 15 added, not a reliable 20-60 line removal.
- Smaller version: use a shared reporter with generation-tagged samples. begin advances the generation under one short synchronous lock, and publish/final_zero uses that same lock to reject older generations before replacing the watch slot. Keep one serial forwarder and explicitly retain the existing parked-callback behavior. This removes per-call tasks and StatisticsPosts while preserving ordering. Removing the parked-post stall requires a separate FrontendEvents-style supersession design and should not be claimed here.

## Verification of MEDIA-03: Negotiation and stream construction read different audio configurations

- Verdict: confirmed with changes.
- Citation check: audio.rs:225-249 supports reading denoise, input device, and header codec fields during setup_call. audio.rs:109 and 143-147 supports rereading device, VBR effort, denoise, and model during setup_input. internal.rs:649-652 and 675-677 confirm concurrent public setters. audio.md:217 supports the advertised/opened rate divergence as a suspected case without a public reproduction.
- Scope correction: input device and denoise can invalidate the negotiated sample rate. Model and VBR effort do not appear in AudioHeader, so their tearing violates coherent next-call setup rather than peer negotiation. The proposal should distinguish these outcomes.
- Break attempt: EarlyCallState is created for a room in room/join.rs:117-123, but RoomController has no EarlyCallState field and calls setup_input at room/controller.rs:157-167 before publication receives that state at join.rs:178-181. Putting a snapshot in EarlyCallState without passing it into RoomController fixes direct calls and leaves the room race intact. Registry test constructors also need the new field.
- Size recount: the repeated reads account for roughly 5-15 removable lines, not 20-35. Snapshot and lock restructuring, room join/controller plumbing, and fixtures add production code. Estimate 30-70 net production lines added plus 30-60 test lines across media, room/join.rs, room/mod.rs, room/controller.rs, and room/registry.rs.
- Smaller version: introduce AudioSetupSnapshot and pass the same value to header creation and setup_input, including room construction. Keep the existing public setters. Add the single setup RwLock only where atomic grouping across setters is required. The device/rate snapshot alone captures the clearest interoperable failure.

## Verification of MEDIA-04: Overlay state and native resources have independent, unowned lifetimes

- Verdict: confirmed with changes.
- Citation check: overlay.rs:45-52 confirms process-global style and statistics, and 56-93 confirms per-instance fields. Setters at 318-349 write both style representations, while drawing reads globals. The detached controller at 137-140 and window thread at 173-194 have no join owner. enable at 363-387 can finish after disable at 393-413 and install its awaited HWND. overlay/error.rs:1 and its cfg-gated variants support the small cfg cleanup. windows.rs:164-188 has early returns after acquiring GDI/GDI+ objects, with releases only at 284-293. lib/main.dart:94 confirms one production construction.
- Additional evidence: build_window can fail at SetWindowPos after CreateWindowExW and has no window guard. GdiplusStartup also has no matching shutdown owner. These strengthen the native-resource finding and make a minimal field-only cleanup insufficient.
- Break attempt: moving statistics onto OverlayState does not order writes from successive room and direct collectors. MEDIAX-01 must accompany this finding or the same stale-clear bug remains in a new location. The internal TelepathyHandle shutdown hook need not change the public FRB shape. FRB regeneration is required only if public lifecycle signatures change.
- Size recount: duplicated/global declarations and setter writes account for about 20-35 removable lines, not 45-70. Serialized lifecycle, window-state passing, drawing guards, construction-error guards, and statistics plumbing can plausibly add 90-170. Estimate 55-145 net added lines.
- Smaller version: first introduce one OverlayState owner, serialize enable/disable, and cancel/join controller and window resources from TelepathyHandle::shutdown. Keep the existing drawing layout. Add native RAII guards in the same change because early returns otherwise bypass the new owner. Apply MEDIAX-01's generation guard to statistics independently.

## Verification of MEDIA-05: Video lifecycle delivery duplicates the frontend dispatcher per peer

- Verdict: confirmed with changes.
- Citation check: call/mod.rs:38-52 confirms one task and unbounded channel per peer with inline callback await. video/mod.rs:109-145 confirms sender ownership and synchronous publication. bootstrap.rs:73 confirms construction per SessionState. frontend_events.rs:59-70 confirms the handle-wide invocation-ordered dispatcher. video_transport-2 supports the ordering gap and also explains why shipped Flutter Terminal handling makes it benign.
- Documentation constraint: frontend-callbacks-pin-resource-owners-2026-12-18.md says to emit frontend observations through FrontendEvents. The current video forwarder is an explicit exception and has the same parked-callback retention shape that the solution removed elsewhere.
- Break attempt: nonterminal supersession must cancel and forget the previous per-session delivery when Terminal arrives. Always retaining unanswered Terminal deliveries can still grow across repeated sessions. That is the existing dispatcher backpressure policy and should be disclosed, while the supersession map itself must not retain completed identities. Invocation order with CallEnded becomes stronger, but completion order remains intentionally unconstrained.
- Size recount: session_video and its direct plumbing account for about 20 production lines. Observation dispatch, per-identity cancellation, and terminal cleanup add roughly 25-50. Production is therefore near neutral to 30 lines added, with tests additional. A guaranteed 0-30 line removal is unsupported.
- Smaller version: route VideoLifecycleEvent through FrontendEvents and supersede only unanswered nonterminal events for the same identity. Retain every Terminal, cancel its predecessors, and remove the identity's supersession entry. No polling, snapshot API, or frontend backpressure change is needed.

## Verification of MEDIA-06: iOS audio activation is acquired before its teardown owner exists

- Verdict: confirmed.
- Citation check: call_audio.rs:59-87 confirms activation before either fallible device setup. Deactivation exists only in stop at 173-177, so an Err before CallAudio construction misses it. room/controller.rs:131-133 and 616-618 confirm duplicated cfg calls. RoomController::run always calls cleanup_room_controller after drive, so the report does not establish the same construction leak for rooms.
- Design check: a guard created before fallible setup and stored in CallAudio or RoomWorkers closes the direct error path and preserves room cleanup. Explicitly dropping it at the current deactivation points avoids changing stream/statistics teardown order. A non-iOS zero-sized guard keeps call sites uniform.
- Test constraint: a non-iOS owner-drop test cannot validate Objective-C activation. It can validate owner structure only. The report correctly requires an iOS target build and forced device failures for behavioral evidence.
- Size recount: the existing duplicated cfg imports and calls occupy roughly 12-20 lines. A 25-45 line guard and owner fields gives the stated 10-30 net addition. This estimate is credible.
- Smaller version: the proposed guard is already the small version. Avoid a broader platform-audio abstraction or changes to web microphone ownership.

## Verification of MEDIA-07: Playback process cleanup cannot be tested through the same command seam as capture

- Verdict: confirmed with changes.
- Citation check: platform/mod.rs:369 is the encoder forwarding wrapper, with the relevant pipe helpers actually at 375-433. Their only production callers are desktop_ffmpeg.rs:461-464 and 502-505. Capture injection exists at 442-475. Playback constructs and spawns ffplay internally at 490-516. The duplicate startup/finish structure is visible at 442-475 and 478-516. The probe test at 600-613 returns successfully when ffmpeg is absent, so it can pass without decoding a sample.
- Break attempt: adding playback(Result<Command>, ...) is sufficient for shell-based process tests. Moving helpers is module cleanup and is not required for that coverage. The silent real-codec probe is a separate CI visibility issue and should have its own explicit ignored/integration-test contract rather than being implied fixed by command injection.
- Size recount: the forwarding helpers occupy 59 production lines, with roughly 110 related test lines in platform/mod.rs. Moving them does not itself reduce production. A playback inner function and wrapper add about 10-25 production lines, while process tests add 60-100. Expect production to grow slightly unless capture/playback code is deliberately consolidated.
- Smaller version: add only the playback command-injection inner function and tests for first-byte readiness, early exit, cancellation with blocked stdin, and reaping. Leave helper relocation optional. Mark real decoder probes as requiring FFmpeg and run them in an environment where absence fails the job.

## Verification of MEDIA-08: One pending display offer is represented as a map and stopped twice

- Verdict: confirmed with changes.
- Citation check: types.rs:244-247 confirms one source. video/mod.rs:179-200 rejects any second local sender while an Offering entry exists, proving at most one pending local offer. call/mod.rs:164 and 235-238 confirm the map and minimum-deadline scan. shut_down at 216-221 stops those entries and immediately calls stop_all. The defensive consistency branch exists at 397-403.
- Effect check: the two shutdown passes do not emit two Terminals for an Offering entry. The first stop removes it synchronously, so stop_all cannot claim it again. This is redundant work and two ownership paths, not a demonstrated duplicate-event bug.
- Existing coverage: video/tests.rs:152 already asserts that a second local display start is refused. A new admission test is unnecessary. Option conversion needs tests that an unknown session ID does not take the live pending offer.
- Size recount: removing the shutdown loop saves five lines, the HashMap import one, and the deadline scan about one or two. PendingOffer gains a session_id, and removals become identity-checked Option::take_if calls. Expect about 5-15 net production lines removed rather than 12-25.
- Smaller version: deleting only the preliminary shutdown loop captures the duplicate-path cleanup in five lines. The Option conversion is a reasonable small follow-up, with identity-checked removal required.

## Additional findings

### MEDIAX-01: An old room collector can clear a new call's overlay statistics

- Kind: bug class
- Evidence: statistics.rs:73 assigns the turn used for frontend ordering, but 92-94 writes LATENCY and LOSS without that turn and 114-119 unconditionally clears all three overlay values. room/controller.rs:637-645 calls rooms.finish, which releases the slot through registry.rs:208-211, before joining statistics. A direct controller sets CONNECTED=true at call/controller/mod.rs:370 when the next call starts.
- Cost today: room A cancels I/O, releases its slot, and has not yet run its collector's final lines. Direct call B acquires the slot, starts a collector, and sets CONNECTED=true. A then runs statistics.rs:117-119 and clears B's latency, loss, and connected state. A periodic A update can also overwrite B before A observes cancellation. The existing StatisticsPosts turn protects frontend posts only.
- Proposal: introduce a handle-owned, generation-aware OverlayStatistics sink. Reuse the collector's turn or a shared statistics-generation token. begin and conditional publish/clear must synchronize with one short synchronous lock so an old clear cannot pass its check immediately before a new begin. Route CONNECTED updates through the same generation. MEDIA-04 may give this sink an OverlayState owner, but per-instance state alone is insufficient.
- Invariants to keep: the latest call owns overlay values, collectors never await the frontend, room and direct connected transitions retain their current timing, and non-Windows remains a no-op. A stale collector may finish without changing current state.
- Bug classes closed: stale periodic overlay writes, stale final zeroes, and stale CONNECTED=false across successive calls, including a timed-out room collector that outlives slot release.
- Size: add 25-45 production lines for the generation sink and call plumbing, plus 35-70 test lines. Touch media/statistics.rs, media/controls.rs or a small overlay-statistics module, direct/room call sites, and tests. Removing the raw global writes offsets about 10 lines.
- Risk: low. No wire, storage, or FRB change. Synchronization is synchronous and outside real-time audio callbacks.
- Verification: unit-test old-turn publish and clear after a newer begin. Add a room-to-direct regression that holds old collector completion across room slot release, starts the next call, releases the old collector, and asserts the new values remain. No Windows window is needed to test the state owner.
- Confidence: high for the reachable ordering, medium for how often scheduling exposes it.
- Smaller version: move the room statistics join before rooms.finish. This is close to line-neutral and closes the normal gap, matching direct-call order. It does not cover a collector that survives the existing timeout/abort policy, so the generation guard remains the complete fix.

### MEDIAX-02: Capability refresh holds the cache lock across FFmpeg probing

- Kind: bug class
- Evidence: platform/mod.rs:343-355 and 357-366 hold CapabilityCache.probe across probe().await. A cached Arc exists but current_with cannot read it during refresh. desktop_ffmpeg.rs:27-30 permits 10-second listings and 5-second decode probes, and 154-163 composes them. call/mod.rs:464-475 gives receiver preparation the single 15-second startup deadline.
- Cost today: a settings refresh can block request_video_source or incoming receiver preparation behind a fresh FFmpeg probe even though a usable cached snapshot already exists. An incoming offer can consume its full startup budget waiting for the cache mutex and then be rejected. This contradicts the adapter-safe capability solution's statement that starting or answering a share never waits for FFmpeg when cached capabilities are available.
- Proposal: separate the cached snapshot lock from a probe-serialization lock. current reads and clones a usable cached Arc without acquiring the probe lock. A caller needing a probe locks only probe execution, rechecks the snapshot, probes, then installs it under the short cache write lock. refresh follows the same execution serialization. This prevents duplicate probes without blocking readers of an existing snapshot.
- Invariants to keep: found runtimes are cached, missing runtimes are retried, settings explicitly refresh, hardware decoders still require sample verification, and one probe executes at a time.
- Bug classes closed: cached reads starved behind settings refresh and offer startup deadlines consumed by unrelated probing. Stale refresh overwrite is avoided by the recheck and single probe execution lock.
- Size: add 10-25 production lines and one field in platform/mod.rs, plus 30-50 lines for gated cache tests. No other module needs changes.
- Risk: low. No wire, storage, FRB, or capability-semantics change beyond removing unrelated waits.
- Verification: seed a valid snapshot, hold refresh_with at a gate, and assert current_with immediately returns the old Arc without invoking its probe. Release refresh and verify replacement. Also cover missing-runtime retry and concurrent refresh/current ordering. No FFmpeg is needed.
- Confidence: high. The lock and await are explicit, and current_with/refresh_with already provide deterministic test seams.
- Smaller version: clone a valid cached value before acquiring any probe execution lock. This small ordering change captures most value while retaining serialized probes.

### MEDIAX-03: Both audio paths use unbounded live-sample queues

- Kind: bug class
- Evidence: audio.rs:105-107 creates an unbounded input processor queue and 178-180 an unbounded output queue. KanalSink::send at 385-388 cannot apply backpressure to the real-time producer. audio_output uses try_send at connections.rs:426-437, but on an unbounded channel this does not bound retained frames. CallAudio and RoomController both use these same paths.
- Cost today: if a network worker is descheduled or an output device stops draining while its stream remains open, frames accumulate without a memory or latency ceiling. When draining resumes, queued live audio can be stale by an arbitrary duration. Room output multiplies the number of output queues by live connections. This is a resource and real-time-delivery class rather than a claim of a remotely reproducible flood.
- Proposal: replace both constructors with explicit small bounded queues based on frame duration. Use nonblocking try_send on both sides and drop the newest frame when full, with per-direction dropped-frame counters and aggregate/rate-limited diagnostics. Preserve the existing jitter buffer as the network reorder boundary. Document that blocking a real-time callback is prohibited.
- Invariants to keep: sequence numbers advance only for packets actually sent, keepalive semantics stay unchanged, output loss accounting includes queue drops exactly once, and direct, room, audio-test, native, and web paths share the same bound.
- Bug classes closed: unbounded queue memory, unbounded playback latency after a stalled consumer, and silent queue saturation when counters are exposed through existing statistics.
- Size: replace two constructors and add roughly 25-50 production lines for full/drop handling and counters, plus 40-80 test lines in media/audio.rs and media/connections.rs. Expect 25-75 net added lines depending on counter plumbing.
- Risk: medium. Wire format and FRB shapes are unchanged. Queue capacity and drop audibility need native and room validation.
- Verification: fill each queue and assert bounded length, newest-frame drop policy, and counter values. Use a fake AudioHost and gated network/consumer progress to cover direct, room, cancellation, and resume behavior without real devices.
- Confidence: high that the queues are unbounded, medium on the best capacity and audible drop policy.
- Smaller version: introduce the two bounded channels and drop counters without changing owners or adding a media graph. Capacity selection is the only product-level tuning decision.

## Considered and rejected

- Collapsing VideoRole, VideoSource, VideoMediaFormat, VideoEnvelope, or static adapter selection. Crossed shares and scoped mixed-version failure require these concepts, and the skill forbids destabilizing the envelope.
- Injecting a second fake network transport solely to make video tests FFmpeg-free. Existing table, coordinator, and Iroh tests already cover those layers. MEDIA-07's external process seam is the smaller missing boundary.
- Unifying CallAudio and RoomWorkers into a general one-input/N-output graph. Membership, per-peer cancellation, stable-ID tombstones, and bounded join classification differ for sound reasons.
- Replacing Capabilities and VideoCapabilities in one pass. They are two public views of one probe and could be derived from one internal snapshot, but this is secondary to cache blocking and would expand the FRB review.
- Treating the native Overlay globals as the entire statistics problem. MEDIAX-01 is an ordering issue that survives relocation into per-instance fields.
- Replacing the thin SoundPlayer wrappers or changing ringtone loading. Their ownership already delegates to telepathy-audio, and conversion inputs and outputs are bounded and validated.
- Adding broad video adapter trait machinery just to test CallVideo::launch. Gated VideoSessions workers cover join races, and process-level command injection covers the external adapter without another runtime registry.

## Cross-subsystem observations

- MEDIA-01 should cover remote Stop and unreadable-control stops as well as the public local Stop command. Final teardown remains joined as required by the video-session skill.
- MEDIA-02 and MEDIAX-01 have the same underlying need for a latest-call generation, but frontend callbacks and overlay values require different delivery policies. A shared generation token is useful, while a shared serial callback forwarder cannot remove a parked-callback stall.
- MEDIA-03 must include rooms in both design and tests. EarlyCallState currently reaches RoomState only after input setup.
- Real FFmpeg and hardware decoder tests should be explicit environment-dependent jobs. Shell-command tests should cover process behavior on ordinary CI hosts.
- The audit correctly rejected deleting room tombstones, the joined video supervisor, stable envelope fields, and the thin playback wrappers.

## Good designs worth copying elsewhere

- VideoSessions couples role/source occupancy to joined worker cleanup and survives cancelled stop waiters.
- VideoEnvelope retains routable identity when a body revision cannot be decoded.
- FrontendEvents separates invocation order from callback completion and supersedes stale level observations.
- AudioTestRegistration removes only its own Arc-identical registration.
- The existing capability tests inject probe futures, making MEDIAX-02 testable without processes.
- EarlyCallState already provides the right ownership location for negotiated audio setup once RoomController receives the same snapshot.

## Coverage

All assigned text files were read in full with numbered lines. Binary probes were inspected completely with xxd. Their sizes are 851, 2,444, and 91 bytes.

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

## Verdict table

| Finding | Verdict | Main correction or result |
| --- | --- | --- |
| MEDIA-01 | confirmed with changes | Include remote and unreadable-control stops. Expect 35-80 added lines. |
| MEDIA-02 | wrong | Shared untagged samples reintroduce stale zeroes, and one serial forwarder retains the stall. |
| MEDIA-03 | confirmed with changes | Pass the snapshot through room construction. Room files and tests are missing from scope and size. |
| MEDIA-04 | confirmed with changes | Add MEDIAX-01 generation ordering. Native ownership work is larger and needs no inherent FRB shape change. |
| MEDIA-05 | confirmed with changes | Specify Terminal supersession cleanup. Production size is near neutral to additive. |
| MEDIA-06 | confirmed | The direct construction leak is real, and the guard is appropriately scoped. Rooms already converge on cleanup. |
| MEDIA-07 | confirmed with changes | Command injection is useful. Helper movement is optional and production does not naturally shrink. |
| MEDIA-08 | confirmed with changes | This is redundant work, not duplicate Terminal emission. Expect 5-15 removed lines. |
| MEDIAX-01 | new, high confidence | Old room collectors can clear new-call overlay state after slot release. |
| MEDIAX-02 | new, high confidence | Cache readers can wait behind unrelated FFmpeg refresh despite a valid snapshot. |
| MEDIAX-03 | new, medium confidence on remedy | Live audio queues have no memory or latency bound and need a validated drop policy. |

## Summary

The report is strongest on video-stop starvation, audio setup tearing, iOS activation ownership, overlay resource ownership, and playback process testing. MEDIA-02 should not be implemented as written. Its shared watch slot permits an old collector's final zero to overwrite a newer call, and its serial callback still stalls behind a parked old post. A generation-tagged reporter is the smallest safe version.

MEDIA-01 needs to include peer-driven stops. MEDIA-03 needs room plumbing and a larger estimate. MEDIA-04 needs generation-aware statistics and has more native cleanup work than estimated. MEDIA-05 must cancel and forget superseded nonterminal deliveries on Terminal. MEDIA-07's useful core is playback command injection, with optional helper relocation. MEDIA-08 removes less code than claimed and does not fix a duplicate-event bug.

Three omissions merit additions. Room teardown can release the slot before an old collector clears global overlay values belonging to the next call. Capability refresh holds its cache lock across probing and can spend an incoming offer's startup budget despite valid cached data. Direct and room audio share unbounded live-sample queues, allowing arbitrary retained memory and stale-audio latency when a consumer stalls.

The generic video model is proportionate to crossed shares, mixed-version isolation, and static platform selection. There is one source and two roles, not two sources. Table, coordinator, routing, and preamble tests already run without FFmpeg. The main remaining test boundary is external process execution, addressed by MEDIA-07. No builds or platform runtime tests were run, and Windows, iOS, hardware decoder, and real FFmpeg behavior remain unverified.
