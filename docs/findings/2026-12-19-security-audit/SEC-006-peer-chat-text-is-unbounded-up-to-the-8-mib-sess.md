# SEC-006 — Peer chat text is unbounded up to the 8 MiB session frame, retained for the whole call, and laid out in full on the UI thread

**Final status (2026-12-22): fixed.** Chat text is limited to 64 KiB. Branch: `security-3-content`. Regression test: `received_text_over_the_limit_is_dropped` in `rust/telepathy-core/tests/core_integration_test/chat.rs`, `sending_a_message_over_a_limit_fails_and_keeps_its_attachments` in `rust/telepathy-core/tests/core_integration_test/chat.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: Any saved contact can trigger it during any direct call with a modified client, and an unmodified client can trigger it by pasting a huge text because the send side has the same frame-only check. It needs the victim to have a call open with that contact, so it is not reachable from an unknown peer or outside a call.; impact medium: The victim's client spends its UI thread for seconds to minutes on one message (27 s for 1 MiB in flutter_tester; a near-8 MiB message did not finish in 7 minutes) and grows memory by hundreds of MiB per message, retained until the call ends; repeated messages can exhaust memory. The effect is confined to the victim's own client during that call and is recoverable by killing the app; there is no data exposure or code execution.) |
| Confidence | high: Every trace line was checked against the current source at e6b42c33 plus the audit branch, including the FrontendEvents dispatcher and ChatBacklog that commit 6f3ff1d9 introduced. The v52 rerun reproduced the real-transport boundary result (8387584 bytes delivered verbatim, red at sec_chat_text_bound.rs:240) and the bounded flutter_tester sink (1048576 code units, 26566 ms first layout, RSS 226820 -> 465260 KiB). The earlier near-8 MiB Dart observation and exact GPU-rendered device timing remain owner-side measurements but are not needed to establish the demonstrated impact. |
| Fingerprint | `flutter-chat-peer-text-unbounded-retained-laid-out` |
| Review chain | found by GLM 5.4 (h44-flutter-utils) → reproduced by GLM 5.4 (v28) → final check by Kimi k3.1-pro (f142) |
| Coverage units | `lib%2Fwidgets%2Fchat%2Fmessage_item.dart%23peer%20chat%20text%20retained%20and%20laid%20out%20without%20a%20size%20bound :: lib%2Fcontrollers%2Fchat_controller.dart%23messages%20list`, `lib%2Fwidgets%2Fchat%2Fmessage_item.dart%23peer%20text%20and%20nickname%20rendering :: lib%2Fwidgets%2Fchat%2Fmessage_item.dart%23Text%20rendering%20of%20peer%20strings` |

## Where the defect is

**Root cause.** ProtocolMessage::Chat.text has no per-field limit; the only bound is SESSION_MAX_FRAME_LENGTH (8 MiB) on the session codec (internal.rs:80, bootstrap.rs:496), and the send-side check in call/chat.rs:22 is the same frame check. Neither the call controller's Chat arm (controller/mod.rs:393-400) nor FrontendEvents::chat (frontend_events.rs:153-156) caps text length or the number of delivered messages; ChatBacklog (frontend_events.rs:201-242) bounds only deliveries the frontend has not yet answered and releases its charge on answer. ChatStateController.messageReceived (chat_controller.dart:117) and messageSent (line 286) keep every message for the call, and MessageItem/TpSelectableText (message_item.dart:55-56, tp_selectable_text.dart:122) renders the full string with maxLines null.

**Intended behaviour.** A contact's chat text should be bounded per message well below the transport frame (proposed 64 KiB) at the core boundary, so oversized text is rejected before it reaches message_received; the chat list should retain a bounded number of messages per call; and a bubble should collapse or truncate long text so its layout cost does not scale with the peer's text length.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (381) — read_message(io.recv) decodes the peer's frame, admitted by the codec up to SESSION_MAX_FRAME_LENGTH (8 MiB, bootstrap.rs:496), into a ProtocolMessage; no per-field check follows.
- **propagation** `rust/telepathy-core/src/internal/call/controller/mod.rs` (394) — ProtocolMessage::Chat { text, attachments } is wrapped in ChatMessage { text, .. } unchanged and passed to self.events.chat(&chat_backlog, ..) (lines 393-400) with no length check.
- **propagation** `rust/telepathy-core/src/internal/frontend_events.rs` (153) — Charges the message against the call's ChatBacklog (unanswered count and bytes only, lines 218-242) and sends Observation::Chat to the dispatcher; the charge is returned when the frontend answers (ChatCharge drop, lines 253-258).
- **propagation** `rust/telepathy-core/src/internal/frontend_events.rs` (268) — Observation::Chat(message) => callbacks.message_received(message) delivers the whole message to the frontend callback.
- **propagation** `rust/telepathy-core/src/flutter/callbacks.rs` (56) — invoke(&self.message_received, chat_message) carries the opaque ChatMessage handle across the bridge to Dart (method at line 55).
- **propagation** `lib/main.dart` (257) — messageReceived: chatStateController.messageReceived hands every received ChatMessage to the chat state controller.
- **propagation** `lib/controllers/chat_controller.dart` (117) — messages.add(message) retains the handle and its text with no size or count check; the list is cleared only by _clear (lines 262-263) when the call ends or changes.
- **propagation** `lib/widgets/chat/chat_widget.dart` (115) — ListView.builder(itemCount: messages.length) (lines 115-116) builds a MessageItem for each visible index and rebuilds on every notifyListeners; on the wide layout this widget is mounted beside the call controls for the whole call (home_page.dart:116).
- **sink** `lib/widgets/chat/message_item.dart` (55) — TpSelectableText(message.text) with no maxLines (lines 55-56); TpSelectableText passes maxLines: widget.maxLines (null) to Text (tp_selectable_text.dart:118-122), so the whole peer string is shaped and line-broken on the UI thread when the item is laid out.

### Evidence
- `rust/telepathy-core/src/internal.rs` (80) — SESSION_MAX_FRAME_LENGTH = 8 * 1024 * 1024 is the only cap a peer's chat text meets.
- `rust/telepathy-core/src/internal/session/bootstrap.rs` (496) — The framed reader is built with max_frame_length(SESSION_MAX_FRAME_LENGTH) (lines 496 and 500); nothing smaller bounds a Chat frame.
- `rust/telepathy-core/src/internal/messages.rs` (87) — Chat { text: String, attachments: Vec<Attachment> } (lines 87-89) declares no per-field size bound.
- `rust/telepathy-core/src/internal/call/chat.rs` (22) — send_chat only checks chat_message_fits_frame (the 8 MiB frame, lines 21-23), so the public send path accepts a near-8 MiB text too; the file is unchanged since 4b98197d.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (394) — self.events.chat(&chat_backlog, ChatMessage { text, .. }) forwards the peer's text verbatim inside the active-call controller loop (commit 6f3ff1d9 replaced the awaited callback with this dispatcher call).
- `rust/telepathy-core/src/internal/frontend_events.rs` (30) — MAX_UNANSWERED_CHAT_MESSAGES = 100 and MAX_UNANSWERED_CHAT_BYTES = 4 * SESSION_MAX_FRAME_LENGTH (line 33) bound only deliveries the frontend has not answered; the bound does not apply to a single message or to messages already delivered.
- `rust/telepathy-core/src/internal/frontend_events.rs` (255) — ChatCharge::drop returns the message and its bytes to the backlog when the frontend answers, so a frontend that answers each delivery never accumulates a charge.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (367) — The chat_backlog.overflowed() arm ends the call with FrontendUnresponsive; a healthy frontend that answers never reaches it, so it is not a bound on text size.
- `rust/telepathy-core/src/flutter/callbacks.rs` (56) — invoke(&self.message_received, chat_message) crosses the bridge with the handle.
- `rust/telepathy-core/src/types.rs` (164) — pub text: String on ChatMessage (struct at line 163), whose timestamp and attachments fields are pub(crate) and which has a &mut self method, so Flutter Rust Bridge exposes it as an opaque handle and each Dart text read copies the string. The receiver field is also public.
- `lib/controllers/chat_controller.dart` (26) — List<ChatMessage> messages = [] has no cap.
- `lib/controllers/chat_controller.dart` (117) — messages.add(message) accepts every received message unconditionally (messageSent at line 286 does the same for the local copy).
- `lib/controllers/chat_controller.dart` (263) — _clear() -> messages.clear() runs only from _adoptCall on a call change (lines 96 and 101) and clearState (line 257).
- `lib/widgets/chat/message_item.dart` (56) — message.text is passed whole to TpSelectableText (line 55) without maxLines.
- `lib/ui/components/tp_selectable_text.dart` (122) — maxLines: widget.maxLines resolves to null for chat bubbles, so Text lays out the full string.
- `lib/screens/home/home_page.dart` (116) — On the wide layout ChatWidget is mounted in the same Row as CallControls (line 109) while a call is active, so the first received message is laid out without user interaction.
- `rust/telepathy-core/src/internal/session/idle.rs` (324) — Outside a call the idle loop logs Chat as session_message_unexpected and drops it; room_handshake.rs:127 discards room chat, so the precondition is an active direct call.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_chat_text_bound.rs` (240) — Red test sec_peer_chat_text_is_bounded_before_frontend: two harness peers in a direct call, one 8,387,584-byte Chat via public send_chat; asserts the victim's message_received text is at most 65,536 bytes and fails with 8,387,584 delivered (v52 rerun at worktree commit 30f18699).
- `test/sec_chat_peer_text_bound_test.dart` (73) — Red test sec_received_peer_text_is_bounded_in_the_chat_list: one 1 MiB peer message through ChatStateController.messageReceived; asserts the TpSelectableText in MessageItem holds at most 65,536 bytes and fails with 1,048,576, 26,566 ms first layout, RSS 226,820 -> 465,260 KiB (v52 rerun).

## Mechanism

During an active direct call a saved contact can send ProtocolMessage::Chat frames whose text is as large as the session frame (SESSION_MAX_FRAME_LENGTH, 8 MiB; internal.rs:80). Since commit 6f3ff1d9 (pull request #140) the call controller no longer awaits the frontend: its Chat arm hands the message to the FrontendEvents dispatcher (controller/mod.rs:393-400), FrontendEvents::chat sends Observation::Chat (frontend_events.rs:153-156), and the dispatcher invokes callbacks.message_received with the whole message (frontend_events.rs:268); the Flutter binding carries the opaque ChatMessage handle across the bridge (callbacks.rs:55-56). The text still crosses verbatim with no length check. The only new bound, ChatBacklog (frontend_events.rs:30-33, 201-242), counts deliveries the frontend has not yet answered (100 messages or 32 MiB per call) and returns the charge as soon as the frontend answers, so it neither caps one text nor limits what an answering frontend retains: one near-8 MiB message is 1 of 100 messages and 8 of 32 MiB. On the Dart side nothing changed: main.dart:257 wires the handle to ChatStateController.messageReceived, which appends it to an unbounded list cleared only when the call ends or changes (chat_controller.dart:26, 117, 262-263), and MessageItem hands the whole string to TpSelectableText with maxLines null (message_item.dart:55-56, tp_selectable_text.dart:122), so the entire text is shaped and line-broken on the UI thread at the bubble's first layout. On the wide layout the chat is mounted beside the call controls for the whole call (home_page.dart:116), so no user interaction is needed. The sending side still applies only the frame check (call/chat.rs:21-23), so an unmodified client pasting a huge text triggers the same effect on the peer. Re-verified by v52 at master e6b42c33 plus the audit branch: two harness peers in a direct call, one 8,387,584-byte Chat through the public send_chat path, and the victim's message_received callback received all 8,387,584 bytes; in flutter_tester one 1 MiB peer message took 26,566 ms of UI-thread time for its first layout and grew RSS by about 233 MiB (226,820 to 465,260 KiB).

## Reproduction (fails on current master)

- Tests: `sec_chat_text_bound::sec_peer_chat_text_is_bounded_before_frontend`, `sec_received_peer_text_is_bounded_in_the_chat_list`
- Files: `rust/telepathy-core/tests/core_integration_test/sec/sec_chat_text_bound.rs`, `test/sec_chat_peer_text_bound_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_peer_chat_text_is_bounded_before_frontend) | test(sec_received_peer_text_is_bounded_in_the_chat_list)'
flutter test --no-pub test/sec_chat_peer_text_bound_test.dart
```

- Native interface and input: I am a contact of the victim with an active direct call. I send one Chat frame whose text is just under 8 MiB (or many such frames); the victim's app accepts it, keeps it for the rest of the call, and spends its UI thread shaping and laying it out, so the victim cannot interact or hang up while that runs.

- Payload / fixture: `ProtocolMessage::Chat { text: "a".repeat(8387584), attachments: [] } in one session frame, sent through the public build_chat/send_chat path`; `ChatMessage with text "a".repeat(1048576) delivered to ChatStateController.messageReceived (fake bridge type in the widget test)`

Observed result: v52 rerun at 30f18699: Rust test FAILED at sec/sec_chat_text_bound.rs:240 in 1.89 s: 'BUG flutter-chat-peer-text-unbounded-retained-laid-out: a contact in an active call delivered 8387584 bytes of chat text to the victim's message_received callback (cap 65536); the only bound is the 8388608-byte session frame, and the frontend retains and lays out the whole string'. Dart test FAILED at test/sec_chat_peer_text_bound_test.dart:73: Expected: a value less than or equal to <65536>, Actual: <1048576>; 'BUG flutter-chat-peer-text-unbounded-retained-laid-out: MessageItem hands the whole 1048576-byte peer text to TpSelectableText (maxLines: null) and the first layout took 26566 ms (RSS 226820 KiB -> 465260 KiB); chat.messages=1'. Earlier verifiers v28 and f115 reproduced the same two failures before master moved (8387584 bytes delivered; 1 MiB laid out in 27,040 ms and 21,950 ms).

## Conditions

- The attacker is a remote iroh peer authenticated only by its endpoint id; the attacker must hold the identity key of a contact the victim saved.
- The attacker must be a saved contact of the victim (unknown peers are closed at admission, connect.rs:64-74) and must be in an active direct call that the victim placed or accepted; chat outside a call is dropped (idle.rs:324) and room chat is discarded (room_handshake.rs:127).
- The victim needs only an open direct call with the contact: on the wide layout the chat is already mounted beside the call controls (home_page.dart:116), so the first message is laid out without further interaction; on the narrow layout the bubble is laid out when the Chat tab is shown.
- Retained text and handles persist until the call ends or changes (chat_controller.dart:96, 263), and each additional peer message increases retained state. A huge bubble pays its layout cost when first mounted and again if it is discarded after leaving the viewport and later rebuilt; an ordinary notifyListeners rebuild with unchanged text does not by itself prove relayout. The new ChatBacklog bound ends the call only when more than 100 deliveries or 32 MiB are unanswered at once, which an answering frontend never reaches.
- Layout time and RSS were measured in flutter_tester with software rendering; the paragraph shaping and line breaking that dominate are the same engine code on device, but the exact stall on a GPU-rendered desktop or mobile build is an owner-side measurement.

## Suggested fix

Bound peer chat text at the core boundary and make the Flutter chat robust to whatever arrives. (1) In the call controller's Chat arm, reject any Chat whose text exceeds a per-message cap (proposed 64 KiB, a new constant next to SESSION_MAX_FRAME_LENGTH): log chat_text_too_large and skip it instead of handing it to the frontend dispatcher; apply the same cap in CallPorts::send_chat so the local UI cannot send one either. The ChatBacklog bound added in 6f3ff1d9 stays as the unresponsive-frontend guard; it is not a text bound. (2) Cap ChatStateController.messages per call (for example keep the most recent 500 in both messageReceived and messageSent) so retention does not grow with the peer's message count. (3) Give MessageItem's TpSelectableText a maxLines with a show-more affordance, or truncate the displayed text, so a bubble's layout cost is bounded regardless of the text length. The red tests assert the 64 KiB bound at both layers.

Suggested changes:

- `rust/telepathy-core/src/internal.rs`:

```rust
/// Maximum chat text, in bytes, accepted from or sent to a peer in one message.
pub(crate) const MAX_CHAT_TEXT_LENGTH: usize = 64 * 1024;
```

- `rust/telepathy-core/src/internal/call/controller/mod.rs`:

```rust
use crate::internal::{MAX_CHAT_TEXT_LENGTH, Result};

// In CallController::call_controller (the Chat arm at lines 393-400):
ProtocolMessage::Chat { text, attachments } => {
    if text.len() > MAX_CHAT_TEXT_LENGTH {
        warn!(event = "chat_text_too_large", len = text.len(), peer.id = %peer);
    } else {
        self.events
            .chat(&chat_backlog, ChatMessage {
                text,
                receiver: identity,
                timestamp: Local::now(),
                attachments,
            });
    }
}
```

- `rust/telepathy-core/src/internal/call/chat.rs`:

```rust
use crate::internal::{MAX_CHAT_TEXT_LENGTH, SESSION_MAX_FRAME_LENGTH};

pub(crate) async fn send_chat(&self, message: &mut ChatMessage) -> Result<(), Error> {
    if message.text.len() > MAX_CHAT_TEXT_LENGTH {
        return Err(ErrorKind::ChatTextTooLarge.into());
    }
    if !chat_message_fits_frame(&message.text, &message.attachments) {
        return Err(ErrorKind::AttachmentsTooLarge.into());
    }
    // Keep the existing active-call and attachment-handling path below this guard.
}
```

- `rust/telepathy-core/src/internal/error.rs`:

```rust
// Add to ErrorKind next to AttachmentsTooLarge:
ChatTextTooLarge,

// Add to the user-facing message match:
ErrorKind::ChatTextTooLarge => "Chat text too large".to_string(),
```

- `lib/controllers/chat_controller.dart`:

```rust
static const int _maxMessages = 500;

void _retainMessage(ChatMessage message) {
  messages.add(message);
  if (messages.length > _maxMessages) {
    messages.removeRange(0, messages.length - _maxMessages);
  }
}

// In both messageReceived and messageSent, replace messages.add(message) with:
_retainMessage(message);
```

- `lib/widgets/chat/message_item.dart`:

```rust
const int _maxDisplayChars = 4000;

// Read the opaque handle once at the start of MessageItem.build:
final String text = message.text;

// In the chat bubble:
child: TpSelectableText(
  text.length > _maxDisplayChars
      ? '${text.substring(0, _maxDisplayChars)}…'
      : text,
  maxLines: 20,
  selectionColor: isSender
      ? context.tp.colors.selectionOnAccent
      : context.tp.colors.selection,
)
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
