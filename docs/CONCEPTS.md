# Concepts

Shared domain vocabulary for this project — entities, named processes, and status concepts with project-specific meaning. Seeded with core domain vocabulary, then accretes as ce-compound and ce-compound-refresh process learnings; direct edits are fine. Glossary only, not a spec or catch-all.

## Identity Switching

### Prepared Identity Switch
A one-use capability representing a validated target identity and contact snapshot whose commit is bound to the origin runtime intent that prepared it.

It holds the exclusive session and call-slot resources required during preparation; dropping it abandons the prepared operation without releasing a later owner's resources.

### Desired Runtime
The identity and contact configuration that the session manager is expected to apply next.

### Runtime Revision
A wrapping identifier advanced for each desired runtime replacement, used to distinguish applied, superseded, and failed readiness requests.

### Runtime Readiness
The state in which the session manager has applied the requested runtime revision, making identity-dependent activity safe to start.

## Session Establishment

### Direct Session Attempt
A peer-scoped request to establish a direct session, identified so that completion and terminal outcomes apply only to the attempt that initiated them.

An attempt remains active while direct dialing or an associated inbound candidate can still publish a usable session; terminal outcomes and runtime teardown end it.

### Session Availability
The observable per-peer state that tells a call request whether a direct session already exists, a direct session attempt may still publish one, or no session can be expected.

Availability changes wake waiting call requests; a request only acquires call ownership after the session is published.

## Session Collisions

### Session
The per-peer state machine wrapping one connection; each peer has at most one current session in the session map. A session outlives individual calls and rooms.

Leaving the session manager's `Active` state ends the sessions from that iteration. Frontends retire their cached session statuses at that transition.

### Glare
Both peers dial each other at the same time, producing two connections. Resolution is deterministic: the connection on which the lower-pubkey side is the client wins on both ends.

### Deferred Candidate
When an existing session is kept over an incoming replacement connection, the replacement parks as a candidate until the predecessor session finishes, then promotes. While parked, it may establish transport and retain one received protocol message, but it must not negotiate that message until promotion.

A candidate challenges the session it waits behind. A peer dials only while it has no session, so a candidate behind a connection that stays silent comes from a peer that has lost that connection, for example because its app was killed and started again. When the peer has been silent on the session's connection for eight seconds, counted from its last datagram, and was heard on the candidate's connection later than 5.5 seconds into that silence, the connection is closed and the candidate takes over. A peer that is silent on both connections is away, and the session waits for it. A datagram after the challenge answers it for good, as after two dials that crossed.

Candidate cancellation must interrupt every parked network wait so manager reset and shutdown can complete even if the replacement peer never finishes stream bootstrap.

## Call Lifecycle

### Call Slot
The single global call ownership token, and the owner of every fact about the call that holds it. A direct call is dialing, ringing, accepted, active or held, and each phase holds what is true only during it: the user's own offer, the open prompt, the user's acceptance, or the wait for a re-drive. A room, an audio test and an identity switch take the slot without a peer. Others see it as `Idle`, `PendingOutgoing` (dialing), `PendingIncoming` (ringing or accepted), `ActiveDirect`, `AwaitingRedrive` (held), `RoomCall`, `AudioTest` or `IdentitySwitch`. On the web it also owns the microphone from when a call opens it until the call's audio takes it.

The slot reports the end of a call itself, before it can be taken again, so the frontend never hears an end after something of the next call.

### Call-Slot Generation
The `CallId`: a monotonic token given to each call that takes the slot and kept across a simultaneous-dial match and while a call is held. Whoever works on a call names it, from the start permit and the hang-up to the activation and the end, so nothing that outlives its call has an effect on the next. The frontend sees it as the `call_id` of call events and chat messages, and as the `prompt_id` while the call rings.

### Hang-Up
The user's end of a direct call, applied to the call slot for the generation it was meant for. An active call ends once its controller has stopped its audio and video. Any other call is over at once, and the negotiation that worked on it finds it gone and withdraws or declines the offer. The call ends without an event, because the frontend already knows. Any other end is reported once.

### Device Thread
The one thread that makes the calls into the audio driver for direct calls, rooms and audio tests, in the order they were asked for: the query for the microphone's rate, the change of the iOS audio session, and the open and the close of every stream. The call that asked waits without blocking, so a hang-up, the end of its session or the end of its peer ends it while a device still opens. A stream that opens after that is closed on the thread and is never heard. During setup, a device that has not answered after twelve seconds ends its call with "The microphone did not respond" or "The speaker did not respond". During a live switch, the current streams keep playing until every replacement opens. A failure or timeout leaves the previous selection in place. While the driver still hangs, later calls are refused with the message for the device that hangs. macOS holds the open of the microphone while it asks the user, so the limit of that one call ends when it starts. When the system starts no thread, the call fails with "Audio could not be started" and queued closes wait for the next thread. The sound player and the list of devices do not use the thread, and the browser has none.

### Start Permit
The signal a public call start leaves on the peer's session inside the same directory turn that took the call slot. It names the call-slot generation it was issued for, and the session honours it only while that call is still dialing. A start that finds the peer's offer ringing accepts it in the same turn and leaves no permit. A start cancelled before its turn changes nothing; after the turn the user ends the call with `end_call`.

### Call Offer
One attempt to start a direct or room call, named by the `offer_id` in its `Hello`. Every answer (`HelloAck`, `Reject`, `Busy`) and the caller's `Withdraw` names the offer it belongs to, so either side ignores a message for an offer it has moved past. A call re-driven on a collision replacement keeps its offer id.

The callee records when an offer arrived and whether the caller withdrew it. The user's acceptance is kept in the call slot with the generation of the call it was given for, so it answers only its own offer and ends with that call. Calling a peer accepts an offer from that peer which crosses the call and means the same call, without a prompt and for as long as the call lasts. Two offers mean the same call when both are direct or both name the same room hash. Crossing offers for different calls both end. If the call loses its session, the acceptance also answers the same offer on a different session, for `HELLO_TIMEOUT` from the user's answer. After that, the same offer asks the user again.

### Held Call
A direct call the user accepted whose session was lost, connected or not yet, waiting for the caller to re-drive its offer on another session. A call the user accepts while its prompt is parked is held from the start. It keeps the call slot in `AwaitingRedrive`, so other callers get `Busy`, and the frontend keeps showing it. It resolves once. The re-driven offer continues the call unnoticed, a local hang-up ends it without an event, and anything else, including the acceptance expiring, ends it with one `CallEnded`.

### Offer Deadline
Each side keeps one deadline per offer and never restarts it. The callee's runs `HELLO_TIMEOUT` from when any session of the peer first received the `Hello` (a deferred candidate's buffered `Hello` included), and covers the prompt wherever the offer moves and the device setup that follows the user's answer. An accepted offer that another session takes over gets `HELLO_TIMEOUT` from then for its setup, and a call that is held waits as its Held Call entry says. On expiry the callee ends the call and sends `Reject` with reason `Unanswered` if a session is there to send it. The caller's runs from its first `Hello` write and is strictly longer (`HELLO_TIMEOUT` plus a margin, plus ten seconds when it sent a ringtone), so expiry is normally decided and reported by the callee.

### Parked Accept Prompt
The open prompt of a ringing call whose session was replaced, by a dial of either side. The call slot keeps the prompt, its deadline and the user's answer, so nothing has to move: the replacement session's negotiation for the same offer listens to it from then on. Without one the user can still accept, which makes a Held Call, or decline, which refuses the offer if it is re-driven. It expires at its offer's deadline, and closes at once on a hang-up, on a `Withdraw` for that offer from any session of the peer, or when the peer offers another call. Expiring counts as unanswered for the Prompt Pause.

### Prompt Pause
The time during which a contact's direct offers are declined without a prompt. It starts at two seconds when the user declines the contact or does not answer, and doubles to a minute. Prompts the caller gives up on count from the third in a row. Accepting a call from the contact or calling it ends the pause.

## Room Lifecycle

### Room Generation
A per-client counter incremented on each room join; orders local room replacements. Not comparable across clients and not part of the room hash (the hash covers members only).

### Goodbye Grace
An outgoing room negotiation that receives a goodbye mid-negotiation waits briefly (500ms) for an affirmative response before ending, because a teardown goodbye from the previous room generation can cross with a fresh join. An outgoing direct offer waits the same time after a goodbye with a reason that the peer may have written for the call both sides just ended. An answer to the offer in that time is handled as usual. Without one the goodbye ends the call with its reason, and the caller withdraws the offer, because the callee may still ring for it. Another goodbye during the wait replaces the held one and keeps its deadline.

## Flutter UI

### Design system

The widget library in `lib/ui/` that every Telepathy screen is built from. It includes the theme, interaction foundations and shared components.

### Token

A named design value read through `context.tp`, such as the panel color, heading style or dialog radius.

### Pressable

`TpPressable`, the shared interaction base for button-like controls. It handles hover and press feedback, the keyboard focus ring, activation and button semantics.

### Shell

`TelepathyShell`, the app root that supplies the navigator, theme, text defaults, scrolling and toast host. Tests pump the shell without starting the window manager or backend lifecycle.

## Home Screen Layout

### Wide layout
The home-screen arrangement used when the window is wider than the project's shared width breakpoint: the contacts area and the call area sit side by side. At or below the breakpoint the same content stacks in a single-column narrow arrangement.

### Compact layout
A height-driven layout mode entered when the window is shorter than the project's height breakpoint, independent of width. Compact trims vertical chrome across the home screen — paddings, section caps, and dispensable visuals shrink or drop — and combines with Wide layout, so a short-but-wide window runs a "compact wide" arrangement. It is unrelated to `TpDensity.compact`, the per-control size adjustment that is the desktop default at every window height.

Compact is decided from height alone; width-gated variants exist for subtrees that only apply in the narrow arrangement. A subtree that reads a different variant than the one that chose its branch is a recurring overflow source.

### Session Manager
The Rust background process that owns the app's networking and session lifecycle. The contacts header surfaces it as a status chip with a restart action when it enters its failed state.

## Calling

### Room
A named group call: a saved set of members who can be dialed together. A room's identity is derived from its member set, so the same members always produce the same room regardless of name; renaming never re-keys it. Rooms always include the local user as a member.

### Active Room
The room the local user is currently in a call with. At most one exists at a time. While a room is active, the UI replaces the contacts list with the room's panel in every layout breakpoint, and the room cannot be renamed or deleted.

### Pending Room
A room whose join has been requested but not yet accepted or failed. Like the Active Room, it is lifecycle-locked against rename and delete, because its list row carries the only hangup control while the join is in flight.

### Session
A per-peer network connection, established lazily with each contact. A session has a status (connecting, connected, unavailable, and so on); only a connected session can carry a call.

### Direct vs Relayed
The two flavors of a connected Session. A direct connection runs peer-to-peer; a relayed connection is forwarded through a relay and has higher latency. Connected contact rows label the flavor in text next to the peer's address.

## Identity

### Peer ID
The string-encoded public key that identifies a user on the network. Every Contact and every room member is referenced by peer ID; user input carrying one is validated before use.

### Contact
A saved peer — nickname plus Peer ID — for direct one-to-one calls. Adding a contact also establishes its Session. The core admits an incoming connection only from a contact of the identity it runs or a member of the current room. Contacts double as the nickname source anywhere a peer ID is displayed, including room member lists.

### Blocked Peer
A Peer ID the user refuses, kept per profile. It is never a contact, and neither a session nor a room can include it until the user unblocks it. The core answers its connections as it answers an unknown peer's. Blocking ends the call, room or join the peer is in as a hang-up does.

## Sharing

### Room Details
The shareable text encoding of a Room — its name and member peer IDs — that one user pastes to another out-of-band. Pasting room details prefills the add-room form after validating every member's Peer ID.

## Video Sessions

### Video Session
A peer-scoped exchange that carries one video source in one direction, with its lifecycle controls and media stream, without owning the underlying call. Its session ID is chosen by the peer that offers it.

### Video Sessions Table
The per-peer set of live video sessions. It admits at most one session per role and source, so both peers can share a display at the same time.

### Joined Teardown
The terminal process that keeps a video session in the table, holding its role and source, until all of its work has finished. Each session reports exactly one terminal event.

### Video Envelope
The fixed wire frame around every video control: session ID, body revision, whether it opens a session, and an opaque body. A peer that cannot read a body rejects or ends only that session.

### Runtime Video Capability
The cached, adapter-probed set of video sources, media formats, and usable decoders that the running target can send or receive. Hardware decoders count only after they decode a sample frame. It is distinct from serializable video configuration, which may name a device or encoder that is no longer available or has no implemented command path.

## Relationships

A Video Sessions Table holds sessions for one peer. Joined Teardown keeps each session's place until it has fully finished, after which the same role and source can start again. Every control for a session travels in a Video Envelope.
