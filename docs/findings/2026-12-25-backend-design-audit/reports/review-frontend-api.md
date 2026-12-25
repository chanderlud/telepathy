# Independent review of frontend-api.md

Reviewed: `area-frontend-api.md` against `614213e1`. Shortened paths follow that report (`core/…` is `rust/telepathy-core/src/…`).

The end-to-end tests run the unmodified `main()` of the app with the real Rust library and real calls between clients in one process, over the app's default public relays. Tests, patches, commands and logs are in `phase3/repro-api/`, starting with its `README.md`. The audited worktree was not touched.

## 1. Runtime results

| Claim | Result | Evidence in `phase3/repro-api/logs` |
| --- | --- | --- |
| A message from one contact shows in the next call with another (API-03, API-08) | **Reproduced.** Ada's second message is on screen in the call with Grace | `base-chat_held_test` and its second run. `base-ordering-unit-test` shows it without a network |
| The same without holding the disk | **Reproduced in 2 of 3 runs.** Ada sends 50 files of 150 KB and a message, then hangs up 150 ms later | `base-chat_free_test-1..3` |
| Two lookups use the wrong key (API-06) | **Reproduced.** The edit dialog says "Anonymous" and the add-room chip shows `d785b495…3653af` for the contact Ada Lovelace | `base-member_names_test` |
| Accept pressed just after the offer expired (API-02) | **Reproduced** | `base-accept_expired_test`, twice |
| Accept pressed just after the caller hung up (API-02) | **Reproduced** | `base-accept_withdrawn_test`, twice |
| Settings stay live after a failed restart (API-04) | **Reproduced**, and worse than described | `base-failed_restart_test` |

Details that the first report does not have:

- **Late Accept.** Six seconds later the app still shows "Connecting" to a caller who is gone. Grace's call is then declined without a prompt, and she hears "did not accept the call". Both tests block the Dart isolate for 1.0 to 1.8 seconds and press Accept before it runs its events, which stands in for one long frame. How often this happens on real devices was not measured.
- **Failed restart.** The test saves an unreachable custom relay. After about 30 seconds the page says `Failed to save or apply network settings: Instance of 'DartError'`. The user answers "Leave" to the unsaved changes question. The relay is still live and stored, the app is still offline, and the reopened page shows the relay as saved with nothing to save.

Two fixes were tried alone on the base:

- `ordering-fix.patch` (7 lines added, 1 removed) makes `chat_held_test`, the Rust unit test and `frontend_callbacks_test` pass.
- `member-names-fix.patch` (10 added, 2 removed) makes `member_names_test` pass. `contact_room_dialogs_test` and `add_entry_dialog_test` still pass.

A prototype of an identified prompt with a synchronous `answer_call` makes both late-Accept tests pass, and Grace's call then rings.

**Not settled**

- An offer declined while the user's own start is waiting (API-01). Not run.
- Calls that start with default settings (API-04). The code argues against it, see API-04 below.
- Anything on the web or on Windows. The wasm target is not installed here, so not even the signature check covers the web.

## 2. Findings

### API-01: Dart rebuilds the call state machine. Confirmed with changes

**Evidence.** `types.rs:137-144`, `slot.rs:16-66`, the 11 emit sites in 9 files, `main.dart:126, 180`, `state_controller.dart`, `call_start_lifecycle.dart` and `unseen_call.dart` all say what the report claims. The cited commits exist with matching subjects.

**The "still permitted today" case is overstated for native builds.** The call button only shows for an online contact, and `stage_call_input` returns at once on native (`media/audio.rs:279-290`). The window is one directory turn, or the wait for a session that has just dropped. On the web it lasts as long as the microphone permission prompt.

**What breaks the proposal:**

1. `CallPhase` has no ending state. `end_call` can take up to five seconds (`internal.rs:60`), and the proposal deletes `beginCallEnding`. The screen would show a live call after the user hung up. The slot already records `hung_up`, so the snapshot needs an `Ending` phase.
2. The slot cannot build every field. `RoomWaiting`, `RoomActive` and the member list belong to the room controller.
3. Four emit sites only learn "a call ended" as a `bool` or an enum without the call's generation: `internal.rs:481`, `iteration.rs:358`, `bootstrap.rs:417` and `idle.rs` above line 222. Each needs a wider return type.
4. `u64` becomes `BigInt` in Dart, as `Statistics` already shows. Use `u32`.
5. Generated Dart equality compares lists by identity, so `previous == next` is never true for a snapshot with a member list.

**Size recounted.** The listed Dart ranges hold about 500 lines (301 in `state_controller.dart`, 67 in `main.dart`, 52, 25, 44 in the three hang-up handlers, 32 in the mock). The call timer, the one-second pause after a call, target checks and an ending state must survive. My estimate is 200 to 280 fewer Dart lines net, and 130 to 180 more in Rust. The figure of 1,000 to 1,500 test lines saved has no count behind it.

**Smaller version.** Put `call_id` on the existing call events and move the two closures out of `main()` into an importable class. The snapshot can follow later on its own merits. None of the defects reproduced here needs it.

### API-02: The accept prompt loses a late answer. Confirmed with changes

**Evidence.** All cited lines support the claim, and the runtime tests settle the reachability question the report left open.

**What breaks the proposal:**

1. *"Exactly one of accepted and closed wins" does not follow from a registry lock alone.* The deadline, hang-up, withdraw and session-stop arms await the directory before they return (`incoming.rs:265-389`). An answer sent into the channel during that await would return `Ok` and still be lost. Each arm must close the prompt first, and closing must return an answer that got in before it.
2. *Showing the call only after an awaited `answer_call` opens a new race.* `Connected` could arrive before the future completes, and `isForUnseenCall` would end the call. A synchronous call avoids this, because the answer and the state change happen in the same turn of the Dart event loop.
3. *"The deadline covers silence" brings back a fixed bug.* `crashed-accept-prompt-leaks-pending-slot-2026-12-01.md` lists "the caller waits the full HELLO_TIMEOUT instead of being rejected" as a symptom. The Dart handler must answer `false` in a `finally` block.
4. The prompt id cannot be the slot generation. A second offer from the same peer can reuse a pending generation.

**Size.** The removed ranges add up to about 125 lines, inside the reported 110 to 150. The prototype adds 79 hand-written Rust lines, part of which is the old adapter kept alive.

**Smaller version.** This finding is already small. Do it early and on its own.

### API-03: Awaited callbacks on three paths. Diagnosis confirmed, proposal overstated

**Evidence.** The mutex held across the Dart future (`flutter.rs:375-379`) is the whole cause of the reproduced reordering. The dispatcher already invokes events in order. The claim that the two remaining waits serve only tests is supported by both cited documents. One of the "three call sites" of `flush_invocations` is a test (`held_call.rs:196`).

**What breaks the proposal:**

1. *It loses call events in its own step 6.* A `Call` event removes its unpulled predecessor, but until API-01 lands these are `CallState` edges. A `RoomJoin`, a `Connected` or the message of a `CallEnded` would vanish.
2. *It can drop valid chat afterwards.* The newer snapshot goes to the tail. The order "active, chat, member joined" becomes "chat, member joined", and the API-08 rule drops the chat because its call is not on screen yet.
3. *It weakens the memory bound.* Pulling again confirms a message. Today the answer comes after its files are saved, so 32 MiB covers what Dart holds. With the queue, either the loop waits for the disk before it sees a hang-up, or unsaved files pile up uncounted in Dart.
4. *Redelivery after a cursor* means keeping or copying every attachment until the next pull. An in-process bridge call that cannot be cancelled does not need it.
5. *"CLI JSON protocol unchanged" is wrong as planned.* System tests park single callbacks through `stall_callback` (documented in `docs/CLI.md:88-94`, `stalls.rs` is 403 lines, 9 lines in `test_scenarios.py` name `_arm_stall`). They also crash the prompt with `crash_accept_prompt`. The report does not mention stalls. CLI `callbacks.rs` cannot shrink from 170 to 40 lines.

**Size recounted.** The listed removals do sum to about 760. With stalls kept and chat confirmed separately I get 350 to 500 net, and nearly 2,000 lines of tests built on parked callbacks change meaning (`frontend/*.rs` and `manager_states.rs`).

**Smaller version, tested.** Release the lock once the callback has been called:

```rust
async fn notify<A>(void: &DartVoid<A>, args: A) {
    let answer = {
        let callback = void.lock().await;
        callback(args)
    };
    if let Err(error) = answer.await {
        error!(event = "frontend_callback_failed", %error);
    }
}
```

Handlers of one kind can then overlap in Dart. `messageReceived` is written for that ("because messages overlap", `chat_controller.dart:138`), and `callState` checks the attempt after its await. The paragraph on the mutex in `frontend-callbacks-pin-resource-owners-2026-12-18.md` needs an update.

### API-04: Settings through three mechanisms. Confirmed with changes

**Evidence.** The duplication, the read-back persistence and the test fakes are as described.

**Wrong or overstated parts:**

- *"The API offers no way back"* repeats a code comment (`networking.dart:869-872`) that is false. The six getters and `update` are enough to restore the old values.
- *A call that starts with default settings* is not reachable for direct calls as described. `acceptCall` returns false until the navigator exists (`main.dart:138`), and `runApp` comes after the settings. From the same lines, a contact who calls during that part of startup is declined and gets the Prompt Pause. I did not run that case.
- *The validators differ*, but the stricter Rust error is routed to the same input, so the user only sees a different message.

**What breaks the proposal.** "Nothing changes on error" cannot hold for the failure that was reproduced. The restart fails 20 seconds or more after the swap, when the relay stays unreachable. Rolling back would also be wrong for a user who enters correct settings while offline. The operation needs two results: refused or invalid with nothing changed, and saved but not connected.

**Size.** 300 to 400 Rust lines removed and 180 to 220 added. The test-only setters at `types.rs:588-613` must survive in some form.

**Smaller version.** About 25 lines of Dart. Restore the old values when the core refuses the restart. When the relay cannot be reached, show the settings as saved with a connection warning. Print `error.message`. My test asserts that discarding works. Under this design the form is clean and never offers to discard, so the test would change with it.

### API-05: Mirrored facades. Confirmed with changes

**Evidence.** All cited lines support it. `NativeTelepathy` has one production consumer, `runner.rs`. The 230 lines are exact.

**Changes.** The CLI needs an error conversion at each call that returns a result, roughly 10 to 20 lines. `ManagerHandle::join` holds the task lock while it waits for the manager to exit (`manager/mod.rs:83-92`), so `start(&self)` must keep its early returns ahead of taking that lock.

### API-06: Contact has two identifiers. Lookup bugs confirmed, migration confirmed with changes

**Evidence.** Both lookups and the map key are as cited. `incoming.rs:213` is the only production use of `contact.id` in the core.

**Changes.** The CLI protocol addresses contacts by id (`contact_by_id` in `runner.rs`), so the CLI needs its own map. The add dialog refuses a second contact with the same peer id, but loading does not. Re-keying must therefore define which stored duplicate wins, or one silently disappears.

**Smaller version, tested.** A `contactWithPeerId` helper and two call sites. Make the fakes return an id that differs from the peer id, or the next such lookup goes unseen again.

### API-07: Limits on both sides. Overstated

The table is wrong on residual bits. Rust checks 2 to 8 on the peer's header (`messages.rs:206-212`) and 1 to 8 in the encoder (`sea/encoder.rs:57-64`). Only the video bitrate is limited in Dart alone. The other pairs are duplicated but enforced in Rust.

**Smaller version.** Check the bitrate in `update_recording_config`, clamp the stored value on load, and leave the rest until one of these limits changes.

### API-08: Chat messages do not name their call. Confirmed with changes

**Evidence.** Supported, including the missing check in `messageReceived`.

**What breaks the proposal:**

1. *The one-line Dart fix loses files.* Returning early for a late message also skips saving its attachments. The core deliberately delivers a last message after the hang-up (`frontend_events.rs:148-154`, `unanswered-chat-outlives-its-call-2026-12-22.md`). The same applies to "a message whose call_id is not on screen is dropped". Keep the message out of the conversation and still save its files.
2. *On today's code it can also drop a first message*, because a `Connected` can wait behind an earlier `callState` handler while chat passes it. Fix the ordering first.
3. `sent_at_ms: i64` is an awkward type on the web. Keep the formatted `time` string.

### API-09: Screen share asks twice. Confirmed

`prepare_video_sender` (`types.rs:697-709`) returns the same reasons in the same order. The size is fair. Not run.

### API-10: Dead exports. Confirmed with one item wrong

`Capabilities._decoders` is read at `video/platform/mod.rs:292` to choose the playback decoder. Deleting it breaks receiving a screen share. The other items hold. The CLI's "not supported" answer for `list_devices` is a missing feature and belongs with API-05.

## 3. Target API

### 3.1 Comparison

| | (a) Pulled queue and snapshot | (b) StreamSink and requests | (c) Callbacks with ids, as one callback |
| --- | --- | --- | --- |
| Ordering | One order for everything. The proposed coalescing breaks it and needs a stricter rule | One order for everything | One order. The dispatcher already invokes in order |
| Chat limit | Needs a separate confirmation after files are saved | No signal from Dart. Needs an acknowledgement call for every message | Exists. The handler's future is the acknowledgement |
| Stalled Dart | Best. Rust holds a bounded queue and nothing piles up in Dart's port | Worst. Every event is posted, and nothing tells the core | Rust stays bounded. Small status events can still collect in Dart's port, as today |
| Throwing handler | Caught in the Dart loop | Caught in the listener | Returned as an error per event, as today |
| Wasm | New pattern of a call that is always pending. `cancel.notified()` is a small precedent | Not proven here. The web build has no log stream | The mechanism already in use |
| CLI | Stalls need a redesign | Needs a second transport, because the sink type belongs to the bridge | One closure. Stalls match on the event |
| Mock backend | A list of events | A stream controller | Calls the same handler with a list of events |
| Migration | About 2,000 lines of tests change meaning at once | Similar, plus acknowledgements | Each step is local. Parked-callback tests keep their meaning |

### 3.2 Recommendation: (c), reduced to one callback

Keep the dispatcher, the backlog and per-event answers. Replace the seven callbacks with one handler that takes one event type, and give calls and prompts ids. This removes most of what (a) removes (the `CoreCallbacks` trait, both callback structs, the generic parameter with its 28 bounds, the video task). It keeps the parts that carry past fixes. If a stalled web page later proves to be a memory problem, the same event type can move to a queue.

The event type, constructor and commands marked *checked* below went through `flutter_rust_bridge_codegen` 2.13.0 and a native `cargo check` with empty bodies. In that check the incoming call type had another name, because the prototype already used this one. The internal Rust types were not compiled.

**Rust, public (checked)**

```rust
pub struct IncomingCall {
    pub prompt_id: u32,
    pub peer_id: String,
    pub ringtone: Option<Vec<u8>>,
}

pub struct ChatAttachment { pub name: String, pub data: Vec<u8> }

pub struct ReceivedChat {
    pub call_id: u32,
    pub peer_id: String,
    pub text: String,
    pub time: String,
    pub attachments: Vec<ChatAttachment>,
}

pub enum CoreEvent {
    Manager(ManagerState),
    Session { peer_id: String, status: SessionStatus },
    /// call_id is the call-slot generation, which only grows.
    Call { call_id: u32, state: CallState },
    IncomingCall(IncomingCall),
    IncomingCallClosed { prompt_id: u32 },
    Chat(ReceivedChat),
    Video(VideoLifecycleEvent),
    Statistics(Statistics),
}

pub struct DnsSettings { pub endpoint: String, pub origin_domain: String }

pub struct NetworkSettings {
    pub listen_port: u16,
    pub bind_addresses: Vec<String>,
    pub relays: Option<Vec<String>>,
    pub dns: Option<DnsSettings>,
    pub pkarr_relay: Option<String>,
}

pub enum NetworkApplied {
    Online { settings: NetworkSettings },
    /// Saved and in use. The manager keeps trying to connect.
    Offline { settings: NetworkSettings, reason: String },
}

/// Nothing changed.
pub enum NetworkSettingsError {
    Invalid { field: NetworkConfigField, message: String },
    CallInProgress,
}

impl Telepathy {
    #[frb(sync)]
    pub fn new(
        host: Arc<Host>,
        network: NetworkSettings,
        screenshare_config: &ScreenshareConfig,
        overlay: &Overlay,
        codec_config: &CodecConfig,
        on_event: impl Fn(CoreEvent) -> DartFnFuture<anyhow::Result<()>> + Send + Sync + 'static,
    ) -> Result<Telepathy, NetworkSettingsError>;

    /// False when the offer has already ended. There is no call to show then.
    #[frb(sync)]
    pub fn answer_call(&self, prompt_id: u32, accept: bool) -> bool;

    /// Returns the time shown beside the message.
    pub async fn send_chat(
        &self,
        contact: &Contact,
        text: String,
        attachments: Vec<ChatAttachment>,
    ) -> Result<String, DartError>;

    pub async fn apply_network_settings(
        &self,
        settings: NetworkSettings,
    ) -> Result<NetworkApplied, NetworkSettingsError>;
}
```

Every other `Telepathy` method keeps its signature, except that `start_manager` takes `&self` and `build_chat` and `video_capabilities` go.

**Rust, inside the core**

```rust
pub type EventAnswer = Pin<Box<dyn Future<Output = ()> + Send>>;
pub type EventHandler = Arc<dyn Fn(CoreEvent) -> EventAnswer + Send + Sync>;

impl<H: AudioHost + Send + Sync + Clone + 'static> TelepathyHandle<H> {
    pub fn new(host: H, network_config: &NetworkConfig, screenshare_config: &ScreenshareConfig,
        overlay: &Overlay, codec_config: &CodecConfig, on_event: EventHandler) -> Self;
    pub fn answer_call(&self, prompt_id: u32, accept: bool) -> bool;
}

impl FrontendEvents {
    pub(crate) fn new(on_event: EventHandler) -> Self;
    // emit, emit_until, emit_and_wait, chat and flush_invocations stay
}

/// Every prompt the user can still answer.
pub(crate) struct OpenPrompts { /* std mutex: next id, answer sender per id */ }

pub(crate) enum ClosedPrompt { Unanswered, Answered(bool) }

impl OpenPrompts {
    pub(crate) fn open(&self) -> (u32, oneshot::Receiver<bool>);
    pub(crate) fn answer(&self, prompt_id: u32, accept: bool) -> bool;
    /// Called first in every arm that ends an offer, before any await.
    /// An answer that arrived before it is returned and must be honoured.
    pub(crate) fn close(&self, prompt_id: u32) -> ClosedPrompt;
}
```

Parking a prompt moves its id and receiver to the replacement session. The statistics forwarder keeps posting one sample at a time and waits for the answer, so at most one is outstanding.

**Dart (generated part checked)**

```dart
sealed class CoreEvent {
  const factory CoreEvent.manager(ManagerState field0) = CoreEvent_Manager;
  const factory CoreEvent.session({required String peerId, required SessionStatus status}) = CoreEvent_Session;
  const factory CoreEvent.call({required int callId, required CallState state}) = CoreEvent_Call;
  const factory CoreEvent.incomingCall(IncomingCall field0) = CoreEvent_IncomingCall;
  const factory CoreEvent.incomingCallClosed({required int promptId}) = CoreEvent_IncomingCallClosed;
  const factory CoreEvent.chat(ReceivedChat field0) = CoreEvent_Chat;
  const factory CoreEvent.video(VideoLifecycleEvent field0) = CoreEvent_Video;
  const factory CoreEvent.statistics(Statistics field0) = CoreEvent_Statistics;
}

abstract class Telepathy implements RustOpaqueInterface {
  factory Telepathy({
    required ArcHost host,
    required NetworkSettings network,
    required ScreenshareConfig screenshareConfig,
    required Overlay overlay,
    required CodecConfig codecConfig,
    required FutureOr<void> Function(CoreEvent) onEvent,
  });
  bool answerCall({required int promptId, required bool accept});
  Future<String> sendChat({required Contact contact, required String text, required List<ChatAttachment> attachments});
  Future<NetworkApplied> applyNetworkSettings({required NetworkSettings settings});
}

/// lib/controllers/backend_events.dart, used by main(), the mock and the tests.
class BackendEvents {
  BackendEvents({
    required StateController calls,
    required ChatStateController chat,
    required StatisticsController statistics,
    required ProfilesController profiles,
    required SoundPlayer player,
    required GlobalKey<NavigatorState> navigatorKey,
  });
  late final Telepathy telepathy;
  Future<void> onEvent(CoreEvent event);
}
```

Rules for `BackendEvents`:

- `onEvent` applies its state change before its first await. For chat it returns the future of the saves, which keeps the backlog limit meaningful.
- A pending call adopts the `call_id` of its first event. Events with an id at or below the last ended call are ignored.
- A chat message of another call stays out of the conversation, and its files are still saved.
- An incoming call is always answered, in a `finally` block. The app shows it only if `answerCall` returned true.

**Size estimate for the whole target.** Rust loses about 410 lines and gains 130 to 150, without the settings step.

### 3.3 Migration

Each step merges alone.

1. **Order.** Apply `ordering-fix.patch` with the Rust unit test. No API change.
2. **Names.** Apply `member-names-fix.patch` and give the fakes distinct ids.
3. **Importable handlers.** Move `acceptCall` and `callState` from `main()` into `BackendEvents` and drive the mock through them.
4. **Failed restart.** The Dart-only version from API-04.
5. **Prompts.** `IncomingCall`, `IncomingCallClosed`, `answer_call` and `OpenPrompts`, still as callbacks. The CLI keeps its JSON and maps request ids to prompt ids.
6. **Call ids.** Widen the four return types from API-01, add `call_id` to call events, and introduce `ReceivedChat` with the one-step `send_chat`.
7. **One handler.** Introduce `CoreEvent` and `EventHandler`, route video through the dispatcher, delete the trait, both callback structs and the generic parameter. Delete `NativeTelepathy` in the same or the next change (API-05).
8. **Settings.** `NetworkSettings` and `apply_network_settings`.
9. **Cleanup.** API-09, and API-10 without `_decoders`.

Later, and only if they still pay for themselves: a plain `Contact` keyed by peer id, and a call snapshot with an ending phase.

## 4. Verdicts

| Finding | Verdict | Runtime | Do first |
| --- | --- | --- | --- |
| API-01 | Confirmed with changes | Not run | Call ids and importable handlers |
| API-02 | Confirmed with changes | Reproduced, prototype passes | Prompt ids with a synchronous answer |
| API-03 | Diagnosis confirmed, proposal overstated | Reproduced, 7-line fix passes | The lock fix |
| API-04 | Confirmed with changes | Reproduced | Dart-only fix |
| API-05 | Confirmed with changes | Not run | As proposed |
| API-06 | Bugs confirmed, migration needs changes | Reproduced, fix passes | The lookup helper |
| API-07 | Overstated | Not run | Bitrate check only |
| API-08 | Confirmed with changes | Reproduced with API-03 | After the lock fix, keep saving files |
| API-09 | Confirmed | Not run | As proposed |
| API-10 | Confirmed, `_decoders` is wrong | Not run | Everything else on the list |

## 5. Summary

All four claimed defects are real. They were reproduced in the unmodified app with real calls.

- **Chat in the wrong call.** A contact's last message can appear in the next call with someone else. The cause is one mutex held while Dart saves a file. Releasing it earlier fixes the failing tests with a change of 7 lines. The report proposed replacing the whole delivery layer for this.
- **Late Accept.** Pressing Accept just after an offer ended leaves the app on "Connecting", and it then declines the next caller without a prompt. A prompt id with a synchronous answer fixes both tests in a prototype.
- **Wrong names.** Two room dialogs look contacts up by the wrong key. A small helper fixes them.
- **Failed restart.** Network settings that the user discards after a failed save stay live and stored, and the page shows them as saved.

The first report is accurate on most evidence. Its main errors:

- The pulled queue would drop call events during its own migration, could drop valid chat, and weakens the limit on unsaved files.
- It overlooks the CLI stalls that system tests rely on.
- Its prompt design can still lose an answer, and it makes a caller wait when the prompt fails to open.
- The one-line chat fix would lose attachments.
- "Nothing changes on error" cannot hold when the relay fails after the settings are swapped.
- `_decoders` is in use, and residual bits are already checked in Rust.

I recommend keeping callbacks, reduced to one handler that takes one event type, with ids for calls and prompts. It gives one order, keeps the existing chat limit and error handling, and lets each step merge alone. The call snapshot can wait, because no reproduced defect needs it.

Open points:

- The web build was not compiled or run.
- The late-Accept tests block the Dart isolate for 1.0 to 1.8 seconds, so they show that the defect is reachable and say nothing about how often it happens.
- The recommended signatures passed the bridge generator and a native `cargo check`. Only the prompt part and the lock fix have run.
- Line counts for changes that do not exist yet are estimates.
