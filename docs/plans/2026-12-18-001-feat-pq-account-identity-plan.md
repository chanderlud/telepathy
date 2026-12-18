---
title: "feat: Post-quantum account identity, linked devices, persistent messages and rooms"
type: feat
status: proposed
date: 2026-12-18
---

# Post-quantum account identity, linked devices, persistent messages and rooms

**Replace the Peer ID with an account.** A user owns one hybrid post-quantum account key. It lives on their main device, can be restored from a recovery phrase, and signs a certificate for every device. Each device generates its own iroh endpoint key and its own hybrid signing key. A contact is an account, and Telepathy resolves it to a signed list of devices, picks one that is likely online and dials it. Before a session carries anything, both devices prove their account and device identity with hybrid signatures bound to that QUIC connection.

The same identity layer then carries persistent 1:1 messages, a store-and-forward mailbox for recipients who are offline, Signal-style linking of new devices by QR code, and rooms that become persistent groups whose identity comes from their own key instead of their member list, encrypted with MLS. Cloudflare Workers and Durable Objects hold what peers cannot: signed device lists, per-device mailboxes and an ordered message log for each room. The services can withhold or delay data, but they cannot forge an identity, read a message or learn who sent it. Calls and messages between online devices keep using iroh.

No backward compatibility or migration is required. The new session protocol takes a new ALPN, existing profiles, contacts and rooms are discarded, and old clients cannot talk to new ones.

See the [domain glossary](../CONCEPTS.md) for current terms. [New concepts](#new-concepts) lists the terms this plan adds; each phase adds its terms to the glossary when it lands.

## Decisions

These were settled with the project owner during planning.

| Topic | Decision |
| --- | --- |
| Account and device keys | The account root key certifies keys that each device generates itself. Only the main device holds the account secret. A lost or stolen linked device is revoked without rotating the account. |
| Device authority | Only the main device links, revokes and renews devices, as in Signal. There is no transfer flow. Restoring the recovery phrase on a new device makes that device the main device. |
| Account recovery | A 24-word recovery phrase encodes the 256-bit account seed. It restores signing power over the account and an encrypted backup of account state (contacts, rooms, grants and settings), but not message history. |
| Hosted services | Accepted, built on Cloudflare Workers and Durable Objects, designed for low cost, high reliability and global distribution. The free plan is the target for a pilot. |
| Offline delivery | A store-and-forward mailbox on Cloudflare, one per device. |
| Accounts per install | Several accounts per install, one active at a time, replacing today's profiles. |
| Web client | A linked device only, with limited or optional local history. It can never be a main device. |
| 1:1 message encryption | Telepathy's own hybrid-authenticated prekey handshake and a ratchet with periodic X-Wing steps, used only for mailbox delivery. libsignal is AGPL-3.0 and Telepathy is MIT, so it is not an option without relicensing. |
| Room encryption | MLS from the start, one leaf per device, with a Cloudflare Durable Object per room ordering commits and messages. |
| Linking | QR codes only, which give post-quantum authentication. Typed codes wait for a standardized post-quantum PAKE. |
| Contact handles | Account IDs, contact QR codes and links. No usernames. |
| Rooms | Rooms keep their name and become persistent groups: a room has its own cryptographic identity, owns its message history and can start room calls. Member-derived room identity goes away. |
| Room roles | Owner, admin and member. The creator is the owner and no other account can ever remove or demote it. The owner may transfer ownership, as an offer the recipient accepts, and may then leave; every other member leaves freely. Admins manage members and settings. |
| Invitations | An invitation adds nothing until the invitee accepts it on one of their devices. Declining and ignoring are both supported. |
| Blocking and lockdown | Blocking an account refuses its messages, calls, introductions and invitations everywhere except a room they share, where its messages are hidden locally. Lockdown mode refuses everything from anyone who is not a contact. |
| Retention | Room messages and mailbox envelopes are kept for 30 days by default. A room's retention is configurable from one minute to 30 days. Membership never lapses with time. |
| Mobile push | APNs and FCM wakeups ship as their own phase after the mailbox. |

## Goals and limits

The plan must deliver:

1. Post-quantum authentication of accounts and devices, in addition to the hybrid key exchange that PR #123 already requires on every peer connection.
2. Linking a new device from the main device by QR code, with optional history transfer.
3. Resolving a contact's account to its devices, choosing one that is likely online and dialing it. The data structures already hold several devices per account, so ringing several devices at once is a later change and not a redesign.
4. Persistent 1:1 messages that do not depend on a call, delivered directly when possible and through the mailbox otherwise.
5. Rooms that are persistent groups with their own cryptographic identity, MLS encryption, persistent messages and room calls.

The design accepts these limits and states them in the product:

- **The seed is the account.** Whoever holds the account seed, through the main device or the phrase, has the same power as the owner and can read the account-state backup with its contact list. Recovery after loss works. Devices alert when a roster appears that the main device did not announce, and contacts see a notice when an account's authority epoch changes, which makes misuse visible without preventing it. After suspected theft or exposure of the seed, the user creates a new account, announces it to the old account's contacts and closes the old account (see [Recovery](#recovery)).
- **The directory can withhold updates.** It cannot forge a roster, but it can serve an older one until its freshness statement expires. The freshness lifetime bounds how long a revocation can be hidden from a contact who learns nothing newer from any other source.
- **The main device is a single point of authority.** A main device offline for 60 days makes the whole account unreachable for new sessions, and a stolen linked device cannot be revoked until the main device is available. Linked devices and contacts warn before this happens.
- **A room whose owner is lost stays as it is.** Authority belongs to accounts, so an owner who loses the seed and every device remains owner and cannot be replaced. Other admins keep managing the room; a room with no other admin keeps working for messages and calls but cannot change its members or settings. Recovering from this is out of scope.
- **Room membership outlives account freshness.** A device of an account whose main device has been offline past the freshness expiry keeps reading and posting in rooms, sees *Open your main device to join calls* in room calls, and cannot make admin changes until the main device renews or revokes it. 1:1 sessions and mailbox delivery to that account stop, as described above.
- **Hybrid signatures are transferable.** A signed handshake or initial message proves who sent it. Signal-style deniability would need a different protocol and is not a goal.
- **Cloudflare sees traffic metadata.** It sees IP addresses, timing and sizes. It can link mailboxes to the accounts that own them, rooms to the mailboxes they wake, and repeated deposits made under one grant, and from these an operator could reconstruct much of the contact and room graph. Rosters are public by account ID and reveal device counts and endpoint IDs, which pkarr resolves to addresses; a setting publishes relay addresses only. The block list and lockdown flag are stored in plaintext so the service can enforce them. It does not see message contents, sender identities on delivered mail, or room rosters.
- **The web client trusts its host.** Whoever serves the web app can ship code that reads a linked web device's keys. Web stays a linked device so that this never exposes the account root.
- **MLS messages carry ML-DSA-44 signatures only.** No MLS suite has hybrid signatures yet. Room membership is still bound to hybrid device certificates, but the per-message signature inside a room has no classical component. See [Rooms](#rooms).

## Cryptographic suite

All new signatures use **RFC 10073 composite ML-DSA-65 + Ed25519** (`id-MLDSA65-Ed25519-SHA512`) with Telepathy-specific context strings. Both components must verify. Telepathy encodes composite keys and signatures in the RFC's raw form inside its own canonical objects, with no X.509.

| Purpose | Primitive | Notes |
| --- | --- | --- |
| Account root, device signing and room genesis keys | Composite ML-DSA-65 + Ed25519 | Public key 1,984 B, signature 3,373 B. |
| Asynchronous key agreement (prekeys, ratchet steps) | X-Wing (X25519 + ML-KEM-768) as a bare KEM, combined with HKDF | The `x-wing` crate implements draft 06. Phase 0 pins draft 06 or vendors the current draft, records it in the suite ID and tests against its vectors. |
| Live transport | iroh QUIC with X25519MLKEM768, enforced by `peer_crypto` | Unchanged from PR #123. iroh's own endpoint authentication stays Ed25519. |
| Hashes, KDF and MAC | SHA-256 and SHA-512, HKDF, HMAC-SHA-256 | Available natively in Workers WebCrypto. |
| Symmetric encryption | ChaCha20-Poly1305 | Per-writer nonce spaces. |
| Room encryption | MLS suite `MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44` from draft-ietf-mls-pq-ciphersuites | Hybrid KEM, ML-DSA-44 leaf signatures. See [Rooms](#rooms). |

**Crate choices for phase 0.** Start with RustCrypto `ml-dsa` and `ed25519-dalek` (already in the lock through iroh) behind a small RFC 10073 adapter, and cross-check against `libcrux-ml-dsa` and the RFC's test vectors, including vectors with a non-empty ML-DSA context. Use `x-wing` for X-Wing and OpenMLS 0.10 with the `draft-ietf-mls-pq-ciphersuites` feature for rooms; both its RustCrypto and libcrux providers implement the chosen suite. Planning research compiled these for native and `wasm32-unknown-unknown`; nothing has run in a browser yet. None of the pure-Rust post-quantum crates has an independent audit, so the suite sits behind one internal interface that can switch to `aws-lc-rs` on native or WebCrypto in the Worker.

**Suite identifier.** Every signed object starts with a one-byte format version and a two-byte suite ID. Suite `0x0001` names the composite signature, X-Wing revision, hash, KDF and AEAD above. A client rejects suites it does not know and never falls back to a weaker one.

## Identities and signed objects

### Keys

| Key | Generated | Held by | Use |
| --- | --- | --- | --- |
| Account seed (32 B) | At account creation, from the OS RNG | Main device secure storage and the recovery phrase | Derives the account root key. Never leaves the main device except as the phrase. |
| Account root key | HKDF-SHA-512 from the seed, with separate labels for the ML-DSA seed (`xi`) and the Ed25519 seed | Main device | Signs device certificates and rosters. |
| Account ID | `SHA-256("telepathy/account-id/v1" ‖ suite ‖ account root public key)` | Public | The identity users share and verify. Shown as Bech32 with the prefix `tp1`, 61 characters, so a mistyped ID is caught before any request. |
| Device signing key | Randomly on each device | That device | Authenticates sessions and signs prekeys, sync events and Worker requests. |
| Device endpoint key | Randomly on each device | That device | iroh `SecretKey`. Its public half is the device's `EndpointId`. |
| Device ID | 16 random bytes per account on each install | Public in the roster | Stable while that account stays on that install. Reinstalling or re-enrolling creates a new device ID and new keys. |
| Device prekeys | Randomly on each device | That device | X-Wing keys and an X25519 ratchet key, signed by the device signing key, for mailbox sessions. |
| Mailbox handle | 32 random bytes per device | That device and the contacts it gives a grant to | Addresses the device's mailbox. Not in the public roster. |
| Account sync key | Randomly by the main device, rotated on every revocation | All current devices of the account | Encrypts account sync events between one account's own devices. |
| Room genesis key | Randomly at room creation, erased after use | Nobody | Signs the room genesis once. Later authority comes from the room's admin list. |
| Room log authority key | Randomly at room creation | Room admins, shared inside MLS | Signs token issue and revocation requests to the room log. |

The recovery phrase is BIP-39 with 24 words over the 32-byte seed. Derivation labels carry a version, so a later seed format cannot collide with this one.

### Canonical encoding

Signed objects need one exact byte encoding in Rust, WASM and the Worker. The existing `speedy` frames stay for session control messages; signed objects use a small, specified encoding: fixed-width big-endian integers, length-prefixed byte strings and lists, fields in declared order, explicit presence bytes for optional fields, and no maps. A new `telepathy-protocol` crate owns these types, their encoding and verification, and builds for native, browser WASM and the Worker. Its test vectors are committed files, so another implementation could check against them. Decoders reject trailing bytes, non-minimal lengths and duplicate list entries.

### Device certificate

Signed by the account root under the context `telepathy/device-cert/v1`.

| Field | Meaning |
| --- | --- |
| `account_id` | Issuing account. |
| `device_id`, `endpoint_id` | The device and the iroh key it must use on every connection. |
| `device_signing_key` | Composite public key. |
| `role` | `Main` or `Linked`. |
| `platform` | `Native` or `Web`. A web device cannot be main and is dialed through relays. |
| `serial` | Increases with every certificate the account issues, across authority epochs. |
| `authority_epoch`, `issued_at` | Epoch and time of issue. Certificates do not expire on their own; the roster decides whether a device is active. |

During enrollment the main device sends the exact certificate body to the new device, which signs it under `telepathy/device-possession/v1` before the main device publishes anything. The main device keeps that possession signature as an enrollment record. The distributed certificate is the body and the root signature, about 5.4 KB.

### Roster

The roster has two signed parts, both signed by the account root.

The **membership roster** (context `telepathy/roster/v1`) lists the account's active devices and changes only when a device is linked or revoked or the account is recovered.

| Field | Meaning |
| --- | --- |
| `account_id`, `account_root_key` | The key must hash to the account ID. |
| `authority_epoch` | Increases when a recovery phrase makes a new main device. |
| `version`, `previous_digest` | Version increases by one with each change, across epochs, and chains to the previous membership roster. |
| `devices` | For each active device: certificate digest, device ID, endpoint ID, role and platform. Exactly one native `Main`. Device IDs and endpoint IDs are unique. |
| `revoked` | Device IDs and certificate serials removed so far. |

The **freshness statement** (context `telepathy/roster-fresh/v1`) names the account, authority epoch, version and digest of the current membership roster, an issue time and an expiry no more than 60 days later. The main device issues a new one every week. Freshness statements are not chained, so renewal adds nothing to the chain.

**Ordering.** Rosters order by `(authority_epoch, version)`. A client stores the newest verified membership roster and freshness statement for every account it knows.

- A roster with a lower authority epoch than the stored one is superseded and discarded silently. This is what an old main device produces after the account has been recovered elsewhere.
- A newer roster in the same epoch is accepted only if it links to the stored one through `previous_digest`. The directory keeps the whole chain, which changes only on device changes, and serves the links after a given version.
- A newer roster that does not link, or two rosters with the same epoch and version, is a fork. The client keeps the old one, refuses new sessions with that account and shows a warning. The warning clears when a roster arrives that links from the stored one with a higher `(authority_epoch, version)`. A contact whose stored roster is itself the fork never sees such a roster, so the warning offers two actions: *Remove contact*, or *Accept the directory's current roster* after the user has checked with the contact out of band, which resets the stored chain.
- A higher epoch is accepted when its root signature verifies, since only the seed can sign it. Its first roster names the last version of the previous epoch it replaces.

The source of a roster (directory, contact card, handshake, account sync) does not matter, since the signatures and the chain decide. The main device sends a roster to anyone only after the directory has accepted it, and the directory accepts a chain suffix so that the main device can repair it after a service restore.

**Time.** Validity checks allow five minutes of clock skew. A client never lets its notion of time move backward past the newest `issued_at` it has verified, so a clock rollback cannot revive an expired statement. A statement issued more than five minutes in the future is a clock error. The client compares its clock with the service's time on its next directory response: if the two agree, the issuing account has the wrong clock, and only that account is held, with *X's device clock is wrong*; if they disagree, the local clock is wrong, and a notice shows the device's clock and the expected range and keeps new sessions closed until it is fixed.

**What a new roster does.** Learning a newer roster or reaching the expiry of a freshness statement revalidates everything that depends on it: open sessions with that account's devices, live calls, queued outbox entries, mailbox sessions and room leaves. A session whose peer device is no longer active closes, a call with it ends, and queued mail for that device is cancelled. An expired freshness statement blocks new sessions and mailbox sends to that account until a fresh one arrives, and existing sessions and calls close as well, with the notice that the contact's account needs its main device. Queued mail for the account stays queued, shows *waiting for the contact's account to renew* and is delivered when a fresh statement arrives. This makes the 60-day lifetime a real bound on hidden revocations without losing what was sent in the meantime.

**Noticing a recovery.** When a contact's roster arrives with a higher authority epoch, the client shows the notice *X recovered their account on a new device* with the device list before and after, as it does for any device change. The safety number does not change, because the account ID does not, so a contact who was not told to expect a recovery asks out of band.

**Renewal.** The main device renews whenever it is online, including from a background push in phase 7. From two weeks before expiry, the account's linked devices tell the user to open the main device, and contacts see that the account will soon be unreachable.

### Contact card

A contact card is what users exchange as a QR code or a `telepathy://contact/...` link. The compact form holds the account ID, a display name, the current `(authority_epoch, version)` as a floor, and an introduction token (see [Delivery grants](#delivery-grants)), which fits a small QR code. The client fetches the root key and roster from the directory, checks that the key hashes to the ID, and rejects a roster older than the floor, so a directory cannot hand a new contact a stale roster. A full card with the root key and roster exists for exchange without the directory. Verification compares a safety number derived from both account IDs, as in Signal.

## Session authentication

PR #123 makes every peer QUIC connection use X25519MLKEM768, so live traffic is protected against recording today and decrypting later. It does not authenticate anything beyond iroh's Ed25519 endpoint keys. The new handshake adds post-quantum authentication of the account and device before the session directory admits the connection.

**ALPNs.** The endpoint advertises `telepathy/session/3` for peer sessions and `telepathy/link/1` for linking. Link connections are rejected unless a linking screen is open. The `peer_crypto` policy, hybrid-only on native through the endpoint hook and in the browser provider, covers both. Neither ALPN accepts 0-RTT data.

**Messages.** The dialer opens the first bidirectional stream; no other stream is accepted before admission.

1. **ClientHello**: offered suites, client nonce, the dialer's account ID and certificate, the account ID it expects to reach, the dialer's own roster version and digest, and the version and digest it has cached for the expected account.
2. **ServerHello**: selected suite, server nonce, the listener's account ID and certificate, its own roster head, the head it has cached for the dialer's account, any newer roster links or freshness statement the dialer lacks, and the listener's signature.
3. **ClientFinish**: any newer roster links or freshness statement the listener lacks, and the dialer's signature. Roster material in a handshake is limited to 48 KiB; anything larger is fetched from the directory after a retryable rejection.
4. **Admit** with the session's privileges, or **Reject** with a generic reason.

**Transcript.** `E = export_keying_material(32, "EXPORTER-telepathy-session-auth-v1", context = ALPN)` after the QUIC handshake completes. The listener signs, under `telepathy/session-server/v1`, the hash of `E ‖ ALPN ‖ ClientHello ‖ ServerHello without its signature`. The dialer signs, under `telepathy/session-client/v1`, the hash of the same input followed by the listener's signature and `ClientFinish` without its own signature. Every field above is inside one of these hashes, including the offered and selected suites, so stripping a suite or reflecting a role breaks a signature. A missing exporter is a failure.

**Order of checks on the listener.**

1. Bound the work before spawning a worker, in the accept loop of [iteration.rs](../../rust/telepathy-core/src/internal/runtime/manager/iteration.rs): at most 16 handshakes in progress per endpoint, 2 per remote endpoint ID, 4 per remote IP on direct paths, and 32 in total over relay paths, where many peers share a relay's address. Each frame before admission is limited to 64 KiB and the whole handshake to 10 seconds.
2. Check that the ClientHello names this account as the one it expects. Look up the dialer's claimed account ID in local policy: a contact that is not blocked, a member of a room the user belongs to, or one of the local account's own devices. If it is none of these, reject generically, before any signature verification, directory request or signing. A blocked account gets the same generic rejection as a stranger for *contact* privilege, so blocking is not revealed; a blocked room member keeps *room member* privilege for the shared rooms only. The only exception is the rate-limited request window after a recovery (see [Recovery](#recovery)), which lockdown mode turns off.
3. Check that the certificate's `endpoint_id` equals `connection.remote_id()` and that the certificate's root signature verifies against the pinned root. Then sign the ServerHello. The handshake itself never contacts the directory.
4. After ClientFinish, apply any roster material it carries, then check that the dialer's device is active under a current freshness statement, and verify both components of the dialer's signature.
5. Recompute privileges from the now-current rosters, then send Admit. If the dialer's device is not active in the newest roster the listener has, reject with a retryable reason; the listener may then refresh that account's roster from the directory, rate-limited per account and outside the handshake.

This equality check in step 3 is the only binding between iroh's Ed25519 endpoint layer and the hybrid account layer, so `docs/protocol/` records it as a mandatory invariant: every connection path, current and future, verifies it before admission, and iroh's endpoint authentication is transport authentication only, never identity. The phase 2 exit tests cover all three paths.

The dialer runs the same checks against the account it meant to reach.

**Privileges.** Admission returns a set: *contact* (direct calls and 1:1 messages), *room member* for specific room IDs (room calls for those rooms only), and *own device* (account sync and, for the main device, device management). A peer that is only a room member cannot place a direct call by leaving out the room context; today's room-hash check in [incoming.rs](../../rust/telepathy-core/src/internal/session/negotiation/incoming.rs) falls through to a direct call, so negotiation must check the privilege first.

**Size.** A cold handshake sends one certificate (device key and root signature), one freshness statement and one handshake signature, about 12 KB each way. Cached certificates and statements cut that to the 3.4 KB signature.

**Glare and sessions.** Collision resolution in [collision.rs](../../rust/telepathy-core/src/internal/directory/collision.rs) keeps comparing the two devices' endpoint keys, since a collision is between two devices. All three connection paths in [connect.rs](../../rust/telepathy-core/src/internal/session/connect.rs) (inbound, direct dial and room dial) authenticate before candidate handoff. Sessions stay keyed by remote endpoint in the directory, with an index from account to its device sessions, and account availability aggregates over its devices.

## Resolving and dialing an account

A contact is an account ID with a pinned root key, a cached roster and per-device history. Starting a session or a call names the account. The runtime resolves it to a device in three steps, all under one deadline of 20 seconds.

1. **Roster.** Use the cached roster unless it has expired, the last dial pass failed, or a peer showed a newer version during a handshake. Otherwise fetch it from the directory with `If-None-Match` on the cached digest. Contacts with open sessions refresh at most once a day. If the directory is unreachable, an unexpired cached roster is enough.
2. **Candidate order.** Active devices in this order: one with an authenticated session already open; ones whose mailbox reports a connected app in the foreground; the one that most recently completed a session with us; the main device; the rest; last, devices the directory reports as not having synced for 45 days or more. Presence is a hint, never authorization.
3. **Dial.** Try candidates one at a time with a per-device connect budget (3 seconds, 6 for a device reported online), capped at the remaining time divided by the candidates left, so an account with many devices still gives each one a turn. The first device that completes the session handshake wins and the rest are cancelled. If every candidate fails, refetch the roster once and make a second pass within the same deadline before reporting the account unavailable.

iroh still turns an `EndpointId` into relay and direct addresses through the configured pkarr and DNS lookup. A presence answer also carries the device's home relay URL, which the dialer adds to the `EndpointAddr` so a cold lookup can skip DNS.

**Prepared for several online devices.** The dial planner returns an ordered candidate list and a stagger interval. Version 1 uses an unlimited stagger, which dials one device at a time. Call ownership moves to the account: a call attempt has an account-level call ID and a set of per-device attempts, across the call slot in [slot.rs](../../rust/telepathy-core/src/internal/call/slot.rs), prompts in [prompts.rs](../../rust/telepathy-core/src/internal/directory/prompts.rs) and offer continuity in [continuity.rs](../../rust/telepathy-core/src/internal/directory/continuity.rs). In version 1 the set has one member. Phase 9 shortens the stagger and forks an offer to every device that answers, with the first acceptance winning.

**Account-level glare.** Endpoint glare in [collision.rs](../../rust/telepathy-core/src/internal/directory/collision.rs) resolves two connections between the same two devices. Two accounts can also call each other from different device pairs at the same moment. Each call carries its account-level call ID, and when a device sees an incoming offer from an account it is already calling, the call placed by the account with the lower account ID survives on both sides and the other is cancelled.

**Messages use a different policy.** The first-device-wins rule applies only to calls. Message delivery dials every active device of the recipient independently, because each device has its own outbox entry.

## Device linking

Linking follows Signal: one device shows a QR code, the other scans it, the user confirms on both devices, and the new device receives a certificate and the account's state. The main device must be online for linking, unlinking and roster renewal, but not for ordinary use of linked devices.

### QR linking

Usually the new device shows the code and the main device scans it. A main device without a camera, such as a desktop, can show the code instead, and the new device scans it; the steps are the same with the dialing direction reversed. Link payloads are accepted only inside the linking screen, never from a deep link or the contact scanner, because tricking users into scanning a link code is a known attack on Signal.

1. The new device generates its endpoint key, signing key and device ID. The displaying device runs an endpoint that accepts `telepathy/link/1` and shows a QR code with its endpoint ID, home relay URL, its role, a 16-byte invitation ID and a fresh 256-bit link secret.
2. The scanning device dials that endpoint over iroh. QUIC already runs X25519MLKEM768, and the dialer checks that `remote_id()` equals the endpoint ID in the code.
3. Both sides derive two confirmation keys with HKDF from the link secret over the TLS exporter, the invitation ID, both endpoint IDs, both roles and both nonces, one key per direction. Each side sends an HMAC of the transcript under its own direction's key and checks the other's. A reflected MAC fails because the keys differ by direction. A 256-bit secret resists quantum search, so the link is authenticated against a quantum attacker as well as encrypted.
4. The main device sends its account ID, display name and certificate. The new device shows that account and asks the user to confirm that this is the account they meant to join.
5. The new device sends an enrollment request: device name, platform, public keys and a signature over the transcript with its new signing key. The main device shows the request and asks the user to confirm.
6. The main device builds the exact certificate body and a resumption key derived from the transcript, sends both, and receives the new device's possession signature over the body.
7. The main device sends the link bundle: the account root public key, the certificate, the roster chain, the account sync key, contacts, rooms with their rejoin keys, the log authority keys of rooms it administers, and settings. From phase 5, history can follow, as an encrypted archive with a snapshot cursor that live messages merge into without duplicates.
8. Only after the new device acknowledges the bundle does the main device sign the next membership roster and a freshness statement and publish them to the directory with compare-and-swap.
9. Both devices record the invitation as used. If the connection breaks before that acknowledgement, the new device reconnects and authenticates with the resumption key, and the main device resumes the bundle only to that device and endpoint.

The link secret works once and expires after five minutes. No server is involved, since one device dials the other through iroh.

**Incomplete enrollment.** If ten minutes pass without the acknowledgement, counted by the main device whenever it runs, it drops the invitation, publishes nothing and tells the user that the linking did not finish, with a *Try again* action; the new device erases its pending keys and shows the same. A device is therefore never in the roster before it holds the account state.

### Typed codes

Version 1 links by QR code only. A typed code would need a PAKE, and the standardized ones (CPace, SPAKE2) are classical, so a quantum attacker active during pairing could impersonate either side. Typed codes return once a post-quantum PAKE is standardized; phase 9 tracks this.

### Unlinking and revocation

The main device removes a device by signing a roster that lists it under `revoked`, publishing it, and sending a new account sync key to the remaining devices over their pairwise sessions or mailboxes. Devices and contacts that learn of the roster apply [what a new roster does](#roster). The account's other devices remove the revoked device's leaves from every room. The directory disables the device's mailbox, closes its WebSocket, removes its push token and tells the mailbox to refuse it, retrying through a durable queue in the account object until each step is acknowledged. A linked device that unlinks itself sends a request to the main device and erases its keys. A revoked device keeps whatever it already decrypted.

**Dead devices.** Certificates do not expire, and a browser can evict a web device's storage without warning. The directory records the last day each device synced its mailbox. After 45 days without a sync, the main device suggests revoking it, senders treat its full mailbox as skipped instead of retrying, and its outbox entries are parked and never shown as a failure; the message's state follows the other devices' receipts, and only an account with no other device shows *queued*. The device stays in the roster until the main device revokes it.

### Recovery

The recovery phrase restores signing power over the account and the account-state backup. It cannot restore message history or the old devices' keys. Before restoring, the screens say that the current main device will be revoked, that each linked device is kept only if the user chooses it, and that rooms whose rejoin key is missing need a fresh invitation, so the user can open the main device first when that is an option.

**Account-state backup.** The main device keeps an encrypted backup of the account's contacts with their pinned root keys and roster heads, the room list with rejoin keys and the log authority keys of rooms it administers, the grants it has issued to contacts, and settings. Messages are never included. The backup is encrypted with ChaCha20-Poly1305 under a key derived from the seed with the label `telepathy/account-backup/v1`, so only a holder of the seed can read it, and is stored in `AccountDirectory` with a version number. Changes made on linked devices reach the main device through account sync. The main device uploads a new backup at most once an hour after a change, signed with the account root, and the directory keeps only the latest, up to 1 MiB.

1. The new device rebuilds the account root from the phrase, fetches the roster chain, and downloads and decrypts the backup with a request signed by the account root.
2. The user chooses which linked devices to keep. The old main device is always revoked.
3. The new device signs a membership roster with `authority_epoch + 1`, the next version, itself as `Main`, and every revoked device listed, together with a freshness statement. It publishes them with compare-and-swap against the exact current head. The root signature is the only authorization the directory needs, so recovery works even if the old freshness statement has expired. Contacts discard any later roster from the old main device, since its epoch is lower.
4. It restores contacts, settings and the room list from the backup and sends a new account sync key to the kept devices, which sync anything newer. It rejoins each room through an external commit, using rejoin keys from the backup or from the kept devices, and a room access token sponsored by a kept device, issued with the log authority key from the backup where the account administers the room, or requested as a fresh invitation, which admins' clients answer on a signed request from an active device of a member account. A room whose rejoin key changed after the last backup, with no kept device to supply the new one, needs that invitation.
5. It sends each contact a fresh grant and its new mailbox handle, through a session when the contact is online and through the contact's mailbox otherwise, using the contact's grant stored in the backup. A former device that wants back in enrolls again with a new device ID and keys.

**Missing or stale backup.** If the backup is missing, for example because the main device was lost before its first upload, or is missing contacts added since, contacts may be unknown to the recovered device. For 30 days after recovery, it treats handshakes from unknown accounts as requests instead of rejecting them, at most ten a day and one at a time, so those contacts can reach it and be accepted again.

**Visible misuse.** The main device announces every roster it publishes to its own devices through account sync. A device that sees a roster its main device did not announce, including one with a higher epoch, warns the user that the account key was used elsewhere, unless the user confirms that they performed the recovery. The intended response to misuse is a new account.

**Starting a new account after misuse.** The old account's devices keep the contact list they already decrypted. From one of them, the user creates the new account and chooses *Announce this account to my contacts*: the new account imports the contact list and sends each contact an announcement naming both account IDs, signed by the new account's device and, where the old device still holds its key, countersigned by it. Contacts see *X says this is their new account* with the new safety number to verify. The user then closes the old account on its main device, or lets it expire; an attacker who holds the seed can keep the old account alive, which is why the announcement carries the old signature when it can.

**Closing an account.** *Close account* on the main device first walks through the rooms the account owns, which must be transferred or, with no other member, closed, and then leaves every room with a leave request. It asks for confirmation, publishes a root-signed closure to the directory and wipes the local database. The directory marks the account closed, deletes its backup, prekeys, grants and mailboxes, refuses roster publishes and serves a tombstone in place of the roster, so contacts see *X closed their account* and stop dialing. Linked devices verify the root-signed tombstone, show *This account was closed* and wipe themselves. Removing an account from a linked device only unlinks that device.

## Hosted services on Cloudflare

One Worker serves a versioned HTTPS API and routes to three SQLite-backed Durable Object classes, plus one Workers KV namespace. The Worker is written in Rust with `workers-rs` and shares `telepathy-protocol` with the clients, so encoding and verification have one implementation. Phase 0 measures Worker CPU for composite verification in WASM against Workers' native ML-DSA-65 WebCrypto support (behind the `webcrypto_modern_algorithms` flag), with RFC 10073 vectors as the gate, and picks one. The service lives in `services/cloud/` in this repository with its own Cargo workspace and Wrangler configuration.

| Durable Object | One per | Holds |
| --- | --- | --- |
| `AccountDirectory` | Account | The roster chain and current freshness statement, device records with their last sync day, signed prekey bundles, the grant generation, the block list and lockdown flag, the closed-account tombstone, and the encrypted account-state backup. |
| `DeviceMailbox` | Device | Encrypted envelopes until acknowledged or expired, the grant generation, the block list and denied grants, a pending-wake flag, push token, pending call and room invitations, and a hibernating WebSocket that also answers presence. |
| `RoomLog` | Room | The ordered log of MLS handshake and application messages, the latest GroupInfo and ratchet tree encrypted under the rejoin key and under each pending invitation key, room access tokens with the class and sequence of their revocation, and wake registrations. See [Rooms](#rooms). |
| `AccountWatermark` (Workers KV) | Account | The highest `(authority_epoch, version, digest)` the directory has ever accepted for the account, and whether the account is closed. KV has no point-in-time restore, which is what makes it a fence. |

Every decision that must be atomic (roster compare-and-swap, prekey claims, mailbox quota, room log append) verifies signatures first, then rechecks the head and commits inside one SQLite transaction. Cloudflare acknowledges a write once three of five replicas in different data centers have it, and each object has one writer.

**Restore fencing.** A roster publish or closure writes `AccountWatermark` first and the directory second, so a crash between the two can only leave the account fenced until the main device retries, never leave a published head unfenced. Every roster read, edge-cache hit or not, compares the head it is about to return with the watermark, which is edge-cached itself, and treats the head as behind when its `(authority_epoch, version)` is lower or its digest differs at the same version; a head that is behind is never returned, and the request falls through to the directory, which answers a retryable error until the main device's next publish repairs the chain, which the compare-and-swap accepts as a suffix. A roster publish, grant mint or backup write for a closed account is refused the same way. A Durable Object restore therefore cannot resurrect a revoked device, from the directory or from a cached copy, for longer than KV takes to replicate a publish, about a minute. The check costs one KV read per roster read, which phase 3 measures.

### API

| Route | Caller and behavior |
| --- | --- |
| `PUT /v1/accounts/{account}/roster` | Main device or recovery. Accepts a membership roster chain suffix and freshness statement only if they verify and extend the stored head. The first roster needs a proof-of-work creation stamp. |
| `GET /v1/accounts/{account}/roster` | Anyone who knows the account ID. Returns the head and freshness statement, cached at the edge for five minutes so repeated lookups skip the Durable Object. |
| `GET /v1/accounts/{account}/roster/chain?after={version}` | Anyone who knows the account ID. Returns the links after a version. |
| `PUT`, `GET /v1/accounts/{account}/backup` | Requests signed by the account root. The main device replaces the encrypted account-state backup if the version is higher; a recovering device downloads it. |
| `DELETE /v1/accounts/{account}` | Signed by the account root. Marks the account closed, deletes its backup, prekeys, grants and mailboxes, refuses later roster publishes and makes roster reads serve a tombstone. |
| `PUT /v1/accounts/{account}/privacy` | A device of the account. Replaces the block list and every grant and token issued to each blocked account, and sets lockdown mode; pushed to every mailbox through the account object's durable queue and inherited by mailboxes created later. Lockdown is public and travels with roster reads. |
| `PUT /v1/accounts/{account}/devices/{device}/prekeys` | That device. Signed prekey bundle, idempotent by key ID. |
| `POST /v1/accounts/{account}/grants` | A device of the account. Mints delivery grants and introduction tokens, or bumps the grant generation to void them all. |
| `POST /v1/accounts/{account}/prekey-claims` | A sender with a grant. Atomically claims one one-time prekey for each active device, or returns the last-resort key, together with each device's mailbox handle. |
| `POST /v1/mail/grant-requests` | A contact whose grant has lapsed. A signed, rate-limited request that the recipient's devices answer with a fresh grant. |
| `GET /v1/mailboxes/{handle}/presence` | A sender with a grant. Returns *online* while the device's app holds a foreground WebSocket, else *unknown*, with its relay URL hint. |
| `POST /v1/mail/deposits` | A sender with grants. Batches of envelopes for several mailboxes. The sender is not identified. |
| `POST /v1/mail/introductions` | A sender with an introduction token or a signed request. A small, rate-limited first message, decline, grant reply or room invitation to an account that has not given the sender a grant. Refused in the recipient's lockdown mode, for blocked senders, and beyond the per-sender invitation limit. |
| `POST /v1/mailboxes/{handle}/sync` | The mailbox's device. Acknowledges delivered IDs, fetches the next page, records the day's sync and gets a one-use WebSocket ticket. |
| `GET /v1/mailboxes/{handle}/events` | The mailbox's device. Hibernating WebSocket that sends a *mail available* hint. |
| `PUT /v1/mailboxes/{handle}/push` | The mailbox's device. Sets or clears its APNs, PushKit or FCM token. |
| `PUT`, `DELETE /v1/mailboxes/{handle}/denied` | The mailbox's device. Denies or restores one grant while the account-level block list propagates. |
| `POST /v1/mailboxes/{handle}/call-invites` | A caller with a grant. Records a signed, expiring call invitation with its account-level call ID, and wakes the device. A later request from the same grant cancels it. |
| `POST`, `DELETE /v1/rooms` | `POST` is a device creating a room: it creates the room log, registers the log authority public key and returns the creator's room access token. `DELETE` is signed with the log authority key and closes the room, deleting its log. |
| `POST /v1/rooms/{room}/log` | A member with a room access token. Appends encrypted entries and gets their sequence numbers; an invitation's scoped token may append one join entry. A revoked token receives *membership ended* with its class and the removal receipt, and may fetch entries up to the one that ended it. |
| `POST`, `DELETE /v1/rooms/{room}/tokens` | `POST` is signed with the room log authority key, or by a current token of the same account, and needs the account object's authorization; it issues or renews a token for a member device. `DELETE` is signed the same way to revoke the tokens of removed devices with a class, or sent with a device's own current token to revoke it. A member can also rotate its own token with its current one. |
| `GET /v1/rooms/{room}/log?after={seq}` | A member with a room access token. Fetches entries after a sequence, the latest encrypted GroupInfo and ratchet tree for joining, and the caller's opaque rejoin material. A revoked token may fetch only up to the entry that ended its membership. |
| `PUT /v1/rooms/{room}/material` | A committer after a removal, rotation or invitation change. Stores the GroupInfo for pending invitations, per-leaf rejoin material and per-removed-leaf removal receipts as opaque blobs. |
| `PUT /v1/rooms/{room}/wake` | A member device. Registers or clears a mailbox handle to wake when the log grows. |

Invitations reach the invitee through `POST /v1/mail/deposits` when the admin holds a grant and through `POST /v1/mail/introductions` otherwise, so no separate route is needed. See [Rooms](#rooms).

**Request authentication.** A device signs the audience, method, path, canonical query, body digest, its account and device IDs, certificate serial, a timestamp and a request ID. The account object checks that the device is active in the current roster, allows two minutes of skew and keeps request IDs for that window in memory; idempotency, not replay storage, protects writes. Idempotency uses a separate, stable operation ID. A mailbox accepts reads and acknowledgements only with a short-lived authorization that the account object issues for one request, so a revoked device loses access as soon as revocation commits.

### Delivery grants

A delivery grant lets a sender use one account's mailboxes, prekeys and presence without telling the service who the sender is.

- A recipient device asks its `AccountDirectory` to mint a grant for a contact. The grant names the account, a grant ID, the operations (deposit, claim, presence, call invite), an expiry of up to 30 days, a quota class and the account's current grant generation, and carries a MAC under a per-account key derived with HKDF from a versioned Worker secret and the account ID. Any Durable Object can check the MAC without a lookup. The Worker secret is the trust root for grants: rotating it (version bump, old versions accepted through their grants' expiry) invalidates every grant at once, so the key derivation, the version format and the rotation procedure are part of `docs/protocol/`, and a rotated secret is tested in phase 3.
- The recipient sends the grant to the contact inside an authenticated session or encrypted message, and renews it in the same way before it expires. A prekey claim returns the mailbox handles of all active devices, so a newly linked device needs no new grants and an offline contact learns its handle when it next sends.
- A lapsed grant does not strand a conversation. When a deposit is refused for an expired grant, the sender's device sends a grant request through `POST /v1/mail/grant-requests`, carrying the lapsed grant itself, whose MAC the account object verifies while ignoring its expiry, so only an account the recipient once issued a grant to can send one. Requests are deduplicated per sender, capped at one per sender per day, answered with the same *accepted* either way and forwarded to the recipient's devices, which re-issue a grant to an account they still list as a contact and send it through the introduction route when they no longer hold a grant to the sender. The queued mail is deposited once the grant arrives. If nothing arrives within 24 hours, the entry offers *Send as request*, which sends through the introduction route and lands in the recipient's Requests. The same request serves a contact whose own devices were all offline when their grants lapsed.
- Each mailbox also stores its account's current grant generation, its block list and a list of denied grant IDs. Bumping the generation, which voids every grant, is pushed to every mailbox through the account object's durable queue. Mailboxes enforce per-grant rate and size limits in the same transaction that admits mail.
- Grants are stable pseudonyms: the service can tell that deposits come from the same grant, though not from whom.
- A contact card carries an introduction token: a grant that allows only introductions, at most three a day per token, so a published card keeps working. A card meant for one person carries its own token, so blocking that person denies it; the published card's token is shared and is what lockdown mode is for. Without a token, a sender can still introduce itself with a request signed by its device key, which reveals the sender's account to the service and is limited to five per sender per day and twenty per recipient per day.

**Requests.** Introductions, room invitations from non-contacts and, for 30 days after a recovery, handshakes from unknown accounts all land in one *Requests* list, where each has *Accept*, *Block* and *Delete*, and expires after 30 days. An introduction from a stranger produces no notification and never reaches a conversation; *delivered* for a request means the recipient's device mailbox acknowledged it, and *accepted* is the recipient's answer. Room invitations from a contact notify like a message. Room invitations sent as introductions count against the sender's five introductions a day and are capped at three a day; invitations from contacts share the recipient's twenty-a-day invitation limit.

**Blocking.** Blocking works on an account ID, whether it belongs to a contact, a room member who is not a contact, or a stranger who sent a request. The account object records the block list together with every grant, token and reply grant it has ever issued to each blocked account, and pushes both to every mailbox; mailboxes created later inherit them. Every route then answers a blocked account exactly as it would an unblocked one and discards the work: prekey claims return a key, deposits, invitations, declines, call invites and grant requests are accepted and dropped, presence answers *unknown*, and a denied grant outranks an expired one so the sender never learns which. The client recomputes privileges at once, refuses the blocked account's session handshakes for *contact* privilege with the generic rejection a stranger gets, closes open sessions and ends a live call as *unavailable*, and cancels outbox entries and pending invitations to it. A shared room keeps its *room member* privilege: the blocked account's room messages and media are hidden locally and it is shown as blocked in a room call. A blocked sender therefore sees exactly what an ignored sender sees, *sent* at most, so blocking is not revealed. Unblocking restores nothing that was refused in the meantime.

**Removing a contact.** Removing a contact voids every grant issued to it, recomputes privileges and closes its sessions and calls at once, so its later messages arrive in Requests as from a stranger, and its handshakes get the generic rejection. Removing does not block, and asks separately whether to delete the 1:1 conversation history.

**Lockdown mode.** A settings switch makes the service refuse every introduction and room invitation that is not backed by a grant the account itself issued, so only existing contacts can reach it; a refused invitation shows its sender *not delivered: X accepts requests from contacts only*. Grant requests are still accepted, because only the account's devices know who is a contact, and they answer only accounts they still list as one. Contact-card introduction tokens stop working while it is on, and the contact card shows *This account accepts requests from contacts only*. The recovery request window is off while it is on. Lockdown does not affect rooms the account is already in.

### Budget and limits

The free plan allows 100,000 Worker requests, 100,000 Durable Object requests and 100,000 SQLite row writes per day across the Cloudflare account, and stops serving until midnight UTC once any of them runs out. Planning modeled about 160 row writes per daily active account per day, seven per 1:1 mailbox envelope, which puts the free ceiling near 625 daily active accounts. That model has no rooms yet. A room append fetches once per member device and can wake every member mailbox, so one busy 100-device room can use a large share of the daily request quota.

The design limits this in several ways:

- Mailbox wakes coalesce: a mailbox already flagged as pending ignores further wakes until its device syncs.
- Roster heads are served at a path without a query string from the edge cache. Cache hits still count as Worker requests but not as Durable Object requests.
- Roster lookups refresh at most daily for contacts with sessions.
- Replay IDs live in memory.
- A WAF rate rule sheds unauthenticated request floods before they reach the Worker.

The free plan suits internal testing only. Any pilot with outside users runs on the paid plan ($5 a month base), where planning estimated about $6 a month for 10,000 daily active accounts and $480 for 100,000, mostly SQLite writes, before rooms. Phase 0 extends the model with rooms, and every phase that adds a route reports measured Worker requests, Durable Object requests, rows read and written, CPU and duration per operation. The schema aims for four or fewer row writes per envelope.

Mailbox limits for version 1: 32 KiB per inline envelope, 2,000 envelopes or 16 MiB pending per device, 30 days retention, acknowledgement only after the recipient has committed, and a short tombstone so a retried deposit is not delivered twice. Phase 0 checks that the largest first message, with a certificate, prekey encapsulations and an attachment reference, fits in 32 KiB.

**Recurring costs.** Phase 0 extends the model with what this design keeps or repeats: Durable Object storage for pending mail, up to 16 MiB per device at 30 days and typically a few hundred KiB; a year of handshake entries per room, about 230 MB for a 100-device room at 64 KiB per commit and ten commits a day; rejoin material and removal receipts, one small blob per leaf per removal; catch-up reads after a long absence; one re-deposit per envelope per 30 days while a device is away; one grant renewal per contact per 30 days; one token renewal per device per room per 30 days; one invitation resend per pending invitation per removal; and one KV read per roster read. The paid-plan estimates are recomputed with rooms before phase 3.

### Outages

If the service is unreachable, established contacts keep working: rosters are cached, iroh discovery and relays are separate infrastructure, and the outbox holds mail until the mailbox returns. New contacts and accounts whose cached roster has expired cannot be reached until it does. Presence comes from a mailbox's live WebSocket, so a device in the background shows as *unknown* and the dial order falls back to history. Rooms have no degraded mode: commits and messages need the log, so every room pauses with the state *waiting for the service* until it returns, and the room list shows that instead of a failure. Operators can restore a Durable Object to a point in time; a restore can roll back rosters and resurrect mail, so clients' stored roster heads, message deduplication and the account watermark are what keep a restore safe.

## Persistent messaging

Chat today is a frame on the call's control stream, kept in memory by Flutter and lost when the call ends. Persistent messaging moves conversations into Rust with their own storage, delivery and API.

**Storage.** Each account on an install has one encrypted database owned by Rust. Native builds use SQLite with SQLCipher, keyed by a random key that Flutter keeps in platform secure storage and passes to Rust at startup. The CLI reads its key from a file or environment variable. The web client stores encrypted records in IndexedDB under a non-extractable WebCrypto key, keeps 30 days of history by default, and can turn history off. One tab per account owns the runtime, elected with a Web Lock; other tabs proxy to it, so ratchet and MLS state have one writer. The store holds accounts, contacts, rosters, rooms and their MLS state, conversations, messages, the outbox, receipts and ratchet state, replacing profile, contact and room storage in [profiles_controller.dart](../../lib/controllers/profiles_controller.dart) and app startup in [main.dart](../../lib/main.dart).

**Messages.** A message has a random 128-bit ID chosen once by the sending device, a conversation ID, the author account and device, a per-device sequence number, a Lamport time, a wall-clock timestamp, and a body: text, attachment references, edits, reactions or receipts. Messages deduplicate on (conversation, authenticated author device, message ID); the same key with different content is rejected and reported. Conversations order messages by (Lamport time, author device, message ID) and accept late arrivals.

**Delivery.** Sending commits the message and one outbox entry per target device in one transaction. A message goes directly over an authenticated session when one is open or opens within the dial budget, and through the mailbox otherwise. Direct delivery needs no extra encryption: an iroh connection already encrypts end to end between the two devices, and relays only forward packets. The recipient commits the message, its deduplication record, its receipt, the ratchet advance, the deletion of used message keys and any consumed one-time prekey in one transaction before acknowledging. Messages delivered directly are authenticated by the session and carry no transferable signature; the first mailbox message carries one. States shown to the user are *queued*, *sent* (accepted by the mailbox), *delivered* (committed by at least one device of the recipient) and, if enabled, *read*. *Queued* always carries the reason: no session and no mailbox yet, the contact's grant or account has lapsed, the recipient's mailbox is full, or the service is unavailable. Mailbox deletion and delivery receipts are separate: the mailbox forgets an envelope when the device acknowledges it, and the sender learns of delivery from an end-to-end receipt.

**Expiry and retries.** An envelope that expires unacknowledged, because that device did not sync within 30 days, is deposited again whenever the sender is online, until the message is 30 days old or the device is revoked. Only then does its outbox entry become *not delivered: X was offline*, with a *Resend* action. A refused deposit, for a full mailbox or a lapsed grant, keeps its entry *queued* with the reason and is retried on every sync of the sender's account and at least once every 24 hours; a closed account is terminal at once. After 24 hours without a mailbox acknowledgement, for any reason, the entry shows *delivery stalled* with a *Retry* action. A message shows *not delivered* only when every target device has failed, and *delivered* as soon as one device commits. The same 24-hour stalled state and retry apply to invitations, grant requests and introductions, which keep retrying until their seven-day expiry.

**Mailbox encryption.** Each envelope is encrypted end to end for one recipient device. Its outer form is the mailbox handle, a delivery ID and an opaque body. Inside the body:

1. *Routing header.* Either an initial-message header, naming the recipient's signed prekey and one-time or last-resort prekey IDs and carrying the X-Wing ciphertexts, or a session tag. Session tags are HMACs of a per-session key over a counter window, so the recipient finds the session in one lookup and an observer cannot link messages.
2. *First message.* The initial header also carries the sender's first X25519 ratchet key, and the recipient's prekey bundle includes a signed X25519 ratchet key, which start the Double Ratchet. The device signing key's signature over the bundle covers the account ID, device ID, endpoint ID, suite ID and every prekey ID with its type, so a bundle cannot be spliced onto another identity. The sender encapsulates with X-Wing to the recipient device's signed medium-term prekey and to its one-time prekey (or last-resort prekey), and derives the session root with HKDF over both secrets and a transcript of both certified identities, the suite, both roles, the prekey IDs and types, and the ciphertexts. The encrypted payload carries the sender's certificate and a signature over that transcript and a commitment to the first payload. The recipient checks that the sender device is active in a current roster and that its account may message this account before it commits the session or consumes a one-time key.
3. *Ratchet.* A Double Ratchet with X25519 steps, plus X-Wing steps: a device includes a fresh X-Wing public key in a message when it has none outstanding and at most every 50 messages, the peer encapsulates to it in its next message, and both mix the secret into the root key, confirmed by the next authenticated message. Healing against a quantum attacker needs traffic in both directions; one-way traffic or a compromised static prekey cannot heal on its own. Skipped message keys are capped at 1,000 per session.
4. *Edges.* Last-resort prekeys keep a replay cache of (prekey ID, ciphertext hash) for their lifetime plus seven days, and have weaker forward secrecy than one-time prekeys. If both devices start a session at once, both sessions stay usable and the one started by the lower device ID becomes primary, as in Sesame. Sending persists the ratchet advance and the exact ciphertext before upload, so a retry resends the same bytes. A message can arrive both directly, as plaintext over an authenticated session, and from the mailbox. The recipient still decrypts the mailbox copy so the ratchet advances, then commits nothing new and acknowledges it as a duplicate.

This protocol is Telepathy's own construction. It needs an independent cryptographic review of the written specification before implementation starts, and tests under loss, reordering and simulated key compromise before release.

**Own devices.** A message is also sent to the sender's other devices, so every device shows both sides of a conversation. Contacts, nicknames, the room list and read positions travel as account sync events, signed by the sending device and encrypted under the account sync key. Each contact entry is a last-writer-wins register ordered by hybrid logical clock and device ID; clocks more than five minutes in the future are clamped, and deletions keep tombstones for 90 days. Trust pins (root keys, roster heads) and room membership are never last-writer-wins: they come only from signed rosters and MLS state.

**Catching up.** Sync events travel through the mailbox and expire with it. A device that comes back after more than 30 days asks a sibling device for a catch-up over an own-device session, as during linking, and receives the current contact list, room list, settings and read positions together with its own account's sent messages. Messages from others that no device of the account still holds are simply absent; the conversation shows *earlier messages unavailable* above the first message it has, rather than pretending nothing is missing. Until a sibling is online, the device shows *Waiting for another of your devices* on the account, and works normally otherwise.

**Attachments.** Attachments up to the inline limit travel in the envelope; the current admission check in [chat.rs](../../rust/telepathy-core/src/internal/call/chat.rs) becomes an encrypted-size limit. Larger ones are encrypted once, uploaded to R2 through a short-lived presigned URL, and referenced with their key and hash in each device's envelope. R2 support comes after inline delivery works.

## Rooms

Rooms keep their name and become persistent groups. Today a room's identity is an XOR of hashes of its members' endpoint keys ([registry.rs](../../rust/telepathy-core/src/internal/room/registry.rs)). A room now has its own identity, so two rooms with the same members are different rooms, and a room stays the same room when its members change. Every room is an MLS group (RFC 9420) in which each member device is one leaf.

**Identity and authority.** The creator generates a one-time genesis key and signs the genesis record: genesis public key, a random 32-byte nonce, creator account, creation time and the MLS suite. The genesis secret is then erased. `RoomId = SHA-256("telepathy/room-id/v1" ‖ genesis)`, and the MLS `group_id` is the room ID. The group context carries two Telepathy extensions: the genesis, and the room roster. The room roster is a checkpoint that lists member accounts with their roles, invited accounts with each invitation key, its ID, expiry and reserved places, the room name, the retention setting, and for each member account the `(authority_epoch, version, digest)` of the account roster the room currently relies on. RFC 9420 does not let an external commit change the group context, so a joiner's evidence travels next to its commit in the same wrapped log entry and the next regular commit folds it into the checkpoint; until then every member derives the same effective roster from the checkpoint and the evidence that follows it in the log.

Roles belong to accounts and are *owner*, *admin* and *member*. The creator is the first owner, and there is exactly one owner at every time. The owner may transfer ownership only to another member, as an offer that the member's device signs and the owner's commit carries; the transfer makes the previous owner an admin. No commit can remove or demote the creator account, or remove or demote the owner, except the creator's own leave request. An account with no active leaf keeps its role. Admins, including the owner, invite and remove member accounts, change roles below owner, and change the name and retention. Recovering an admin's account keeps its role. Room membership never lapses with time: the room checks only its own roster and tokens, so a member whose account's freshness statement has expired keeps its leaves, role and room access token, and keeps reading and posting. An admin's commit must carry a current freshness statement for its author's account, so a room whose only admin has been away for more than 60 days keeps working for messages and calls among its other members, and its admin actions wait for the admin's main device to renew.

**Suite and credentials.** Rooms use `MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44` from draft-ietf-mls-pq-ciphersuites, which pairs the X25519 + ML-KEM-768 hybrid KEM with ML-DSA-44 leaf signatures. A leaf's credential is compact: the account ID, the device certificate digest, and a composite signature by the device signing key over the domain-separated leaf contents (HPKE key, signature key, capabilities, and for update and commit leaves the group ID and leaf index), with the signature field itself left empty. Certificates are fetched from the directory or room log by digest and cached. The countersignature binds both MLS keys to the device's hybrid key, so a break of ML-DSA-44 alone cannot add or impersonate a device. MLS's own per-message signatures are still ML-DSA-44 alone, because no MLS suite has hybrid signatures yet. Phase 0 must show that OpenMLS lets Telepathy add and check this countersignature on updates, commit paths and external commits; otherwise a private-use composite signature scheme becomes required before phase 8.

**Membership rules.** Whether a commit is valid depends only on the room's current state and on evidence carried in the log, never on a member's own roster cache or clock, so every member reaches the same verdict.

- A commit that relies on a newer account roster than the room roster records, for example to add a newly linked device or remove a revoked one, carries that roster's chain links and freshness statement, and updates the recorded version.
- An admin's commit can remove member accounts and their devices, change roles below owner, invite an account, cancel an invitation, accept a transfer, and change the name and retention. It is valid only if its author is an admin of the effective roster with a current freshness statement for its own account, a transfer names exactly one member, and nothing removes or demotes the creator or the owner except the creator's own leave request.
- Leaves are added only by external commits; a regular commit never adds a leaf, so nobody enters a room without a device of theirs producing a commit.
- A device of a member account joins by external commit if the carried roster lists it as active. A resync, which replaces the device's own stale leaf, must also carry a pre-shared key derived from the current rejoin key, so a stolen signature key alone cannot take a member's place. This is how a newly linked, recovered or long-away device enters its account's rooms.
- A device of an invited account joins by external commit whose evidence names the invitation and carries a fresh roster statement listing the device as active. Consent comes from the countersigned credential of the joining device, which only the invitee's devices can produce, never from knowing the invitation key, which the inviter also knows. The first join consumes the invitation.
- Any member can remove a leaf whose device the carried roster revokes. A member that learns of a revocation does not reject anything retroactively; it commits the removal with the evidence.
- Any member other than the leaving account can commit the removal of an account whose device has published a signed leave request, which the commit carries. This is the only way an account leaves, because RFC 9420 makes a commit that removes its own committer invalid.
- Capacity is a public rule: an invitation commit is invalid if the room's leaves plus its reserved places would exceed the cap, and so is a join that would, so two invitations or joins racing for the last places resolve by log order and the losers are told the room is full.
- Expiry is judged against the time the log assigned to the entry, not the member's clock. It applies to invitations and to the freshness statements a commit carries, never to membership itself.

**Ordering.** `RoomLog` is an append-only log with sequence numbers and does not interpret entries. Every entry is wrapped in AEAD under the room's log key, leaving only the entry type, parent epoch and size visible to the service. The log key is derived from the rejoin key. The wrapping also hides external commits, which RFC 9420 requires to be MLS public messages and which would otherwise show the joiner's credential. For each epoch, every member takes the first commit in log order that passes the public checks: signatures, countersignatures, membership rules and evidence. Every member evaluates these checks the same way, so they all select the same commit.

A malicious member could still encrypt valid path secrets to some members and garbage to others. A member that cannot process the selected commit does not pick another one. It rejoins by external commit and reports the committer to the admins. A member whose own commit lost the race settles it as described under Concurrent admin changes.

A committer publishes the new GroupInfo and ratchet tree, encrypted under the rejoin key and under every pending invitation key, only after reading its commit back as the selected one, and tags them with its sequence number, so nobody joins an epoch that never happened. Pending invitation keys travel inside the room roster, so every member can republish for them; a removed member cannot read the result, because the whole entry is wrapped under the rotated log key first.

**Concurrent admin changes.** Two admins can commit against the same epoch. The log selects one; the other has a stale parent epoch and is never selected. Its author's client reads the selected commit and settles what it wanted against the new state, so two admins never fight:

- A rename, retention change or role change that conflicts with the selected commit is dropped, and its author is told what won, for example *B renamed the room first*.
- An invitation for an account the selected commit already invited is dropped, and its author sees the existing invitation. An invitation that no longer fits the room's capacity, because the selected commit invited someone else first, is dropped with both counts and a *Retry* action. An account that is a member with no active leaf can be invited again.
- A removal, or an invitation cancellation, is resubmitted once in the next epoch if its target is still a member or invitee, and dropped with an explanation if the target became owner, already left or already joined. A resubmitted removal also cancels that account's pending invitation.
- A commit whose author lost the authority to make it, because the selected commit removed or demoted them, is dropped and its author is told. When two admins remove each other, the author of the selected commit stays and the other learns who removed them.

**Detecting a lying log.** Members exchange the log head, the selected commit digest and the MLS epoch authenticator over their authenticated sessions and in room call setup, since the log itself is controlled by the service. A mismatch means the service served different logs; members stop sending in that room and report it. This detects a partition but cannot prevent one. After a service restore, members rejoin from the log, and halt only if two entries hold the same sequence.

**Joining and rejoining.** A device joins its account's room by external commit, using the GroupInfo and ratchet tree published in the log and a room access token (see Access tokens). The rejoin key is exported from the MLS key schedule of the most recent epoch that removed a leaf or pruned an invitation, so any removal, including of a revoked device, and any invitation that ends rotates it. Members copy rejoin keys to their own devices through account sync and the link bundle. The committer of a rotation also publishes, for every remaining leaf, the new rejoin key encrypted to that leaf's HPKE key, which `RoomLog` stores as opaque per-device rejoin material; a device that was away across the rotation fetches it with its token and is never locked out of a room it is still in. A device with no current rejoin key, because none of its account's devices has it and none of its leaves is in the tree, needs a fresh invitation.

**Access tokens.** Each member device has its own room access token, which expires after 30 days. Tokens are issued by an admin's signed request, which is how an invitation carries its first token and how a recovered admin restores its own, or by sponsorship, where any current token of an account asks for a new token for the same account, which is how sibling devices and recovered accounts with a kept device get theirs. Issuing, sponsoring or renewing a token needs a short-lived authorization from the account object, which refuses closed accounts and devices not active in the current roster, so closure and revocation reach every room within 30 days at most, and at once where an admin revokes on a removal commit. Revoking a token records a class, *removed* or *left*, and the sequence of the entry that ended membership, and clears that device's wake registration. An admin's signed request revokes the tokens of removed devices, and a device revokes its own with its current token. No mass rotation is needed, so the other members' devices keep their access across a removal.

**Log authority key.** The key that signs token requests is known only to admin accounts' devices. It rotates whenever an admin account is removed or demoted and whenever a device of an admin account is revoked: the first admin to apply that change generates a new key, sends it inside MLS encrypted to each remaining admin device's leaf key, and registers it with `RoomLog` signed by the old key, after which the old key stops working; a second registration fails and its author adopts the winner's key from the MLS message. The window in which a removed admin can still use the old key lasts until that registration, normally seconds. Admins keep the current key in the account-state backup, so a recovered admin can issue itself a token and rejoin without another admin's help.

**Messages and retention.** A room message is encrypted once and stored once in the log. Members fetch from their last sequence and discard entries whose ciphertext hash they have already processed before handing them to MLS. Application entries are kept for the room's retention: 30 days by default, set by admins anywhere from one minute to 30 days, applying to entries logged after the change; members delete their local copies on the same schedule, and a member can shorten retention for themselves without changing the room. A 1:1 conversation has no server-side retention beyond the mailbox's 30 days and keeps messages locally until the user deletes them. Handshake entries are kept for one year. When the log grows, `RoomLog` sets the pending-wake flag of each registered mailbox, which sends at most one hint until that device syncs. Members can also send room messages directly over iroh to other members' online devices as a fast path. The log copy is authoritative, and duplicates collapse on message ID.

**Being away.** A device back within the handshake retention shows a gap marker for application entries it no longer has and keeps its leaf. A device back after the handshake retention, or whose buffered epochs overflow, rejoins by resync, without asking the user, and marks the gap. Nothing else about its membership changes, so being away for any length of time never costs a member their place in a room or needs an administrator while the device keeps its keys. Sibling devices fill the gap from their own copies where they have them.

**Epoch rules.** An application message must use the epoch in force at its position in the log. Members buffer messages for at most three future epochs and 2,000 messages. After applying a commit that removes a leaf, members discard any later-arriving message from that leaf, even from an earlier epoch. A new member reads from the epoch they joined, since MLS gives them no keys for earlier messages. A removed member's outbox entries and room media are cancelled as soon as their removal is applied.

**Calls.** A room call is announced by a room message carrying a call ID, and members join through their authenticated sessions. Call admission checks that the peer's account is in the room roster and its device has a current leaf, and does not require both sides to be in the exact same epoch. Sessions need a current freshness statement, so a member whose account has expired sees *Open your main device to join calls*. Room generation stays as the local counter that orders one's own joins.

### Invitations

An invitation needs the invitee's consent, so no leaf exists until they accept.

1. The admin picks a contact, or an account that is not a contact. The admin's device reads the invitee's lockdown flag from the directory and refuses with *X accepts invitations from contacts only* when it is on, then checks capacity (see Limits below), counting an invitation that has already expired as free.
2. The admin's device generates a one-time invitation key, issues a token scoped to the invitee with the log authority key, and commits a room roster change that lists the account under `invited` with the invitation key, its ID, an expiry of seven days and the invitee's active device count as reserved places. After reading its commit back as the selected one, it publishes the GroupInfo and ratchet tree encrypted under the invitation key.
3. It sends the invitation, which names the room, the inviter, the invitation key, the current rejoin key, the scoped token, the GroupInfo's sequence, the expiry and a one-use reply grant for the admin's mailbox, to each of the invitee's device mailboxes with the invitee's grant, or through the introduction route when the admin has no grant. The admin sees the same delivery states as for a message, with the reason when it is not delivered and a *Retry* action; a terminal refusal cancels the reserved places.
4. The invitee's devices show the invitation in Requests, with a notification when it comes from a contact, and with *Accept*, *Decline*, *Delete* and *Block*, synced to siblings. *Accept* on any device makes that device join by external commit that names the invitation, which consumes the invitation and moves the account to *member* in the effective roster; the device then sponsors full tokens for itself and each sibling and syncs the rejoin key to them, and the siblings join the same way. *Decline* returns the reply grant with a signed decline, on a best-effort basis, and the admin's client commits the cancellation. Accepting an invitation that has expired, been cancelled or no longer fits says which, with *Ask A to invite again*. An invitation that is neither accepted nor declined expires by the log's clock, and any member's next commit prunes it.
5. The admin's device shows the invitation as *waiting for delivery*, *delivered*, *accepted*, *declined* or *expired*, and the room lists *invited* accounts separately from members.

While invitations are pending, every committer republishes the GroupInfo under their keys, and whenever a removal or a pruned invitation rotates the rejoin key, admins' clients resend each pending invitation with the new key as part of applying that commit. Invitations to a contact use the contact's grant and are limited only by the mailbox quota. Invitations sent as introductions count against the sender's introduction limit, are capped at three per day per sender, and are refused by the recipient's lockdown mode and block list, which the admin sees as the delivery reason. An admin who shares a room with the invitee but is not a contact of theirs uses the introduction route as well.

### Leaving and removal

**Leaving.** A member leaves from any of their devices. That device publishes a signed leave request for its whole account, then revokes its own room access token with the class *left*, clears its wake registration, leaves any room call and marks the room *left*; its siblings do the same when they sync. Any other member's client commits the removal of the account's leaves, carrying the leave request, and admins' clients do so promptly. Only the owner must hand over first: the UI offers Leave only after a transfer has been accepted, and an owner who is the last member leaves by closing the room, which deletes its log and shows *Room closed* to anyone still holding an invitation. A member who is the last one left in a room they do not own abandons it: the same local steps, no commit.

**Removal.** An admin removes an account with a commit that removes all of its leaves, then requests token revocation for those devices with the class *removed*. Every admin's client sends the same request when it applies a commit that removes an account's last leaf without adding one for it, with the class *left* when the commit carries that account's own leave request and *removed* otherwise; a resync, which replaces a leaf, revokes nothing. The tokens of devices that were offline are therefore revoked even when the removing admin goes away before they return, and a leaving member's offline siblings are covered as well.

**Knowing why.** `RoomLog` records the class and the sequence number of the commit that ended membership alongside each revoked token, and the committer of a removal also stores the entry encrypted to each removed leaf's key as a removal receipt, which `RoomLog` keeps without expiry, as opaque as the log itself. A request made with a revoked token receives the class, the sequence and the receipt, and may fetch entries up to and including that one, under the same wrap as before, so a member who was away across several rotations can process each one and still read the entry that removed them; nothing after it is readable, because the removal rotated the key. The client shows *You were removed from R by A* or *You left R*, from the receipt if the entry has been pruned, keeps the room in the list as read-only with its history, cancels its outbox entries and room media, leaves the room call at once, clears its wake registration and syncs the state to its sibling devices. A later invitation back into the room reuses the same local room entry and marks the gap.

**Live calls.** When a member applies a removal commit, it ends every room call stream and the call session with the removed account's devices, and rejects new ones from them. A removed member in a room call is disconnected as soon as the others apply the commit and sees the removal notice.

**Archive and mute.** A member can archive a room, which moves it out of the main list until a new message or invitation arrives, and mute it, which silences its notifications. Both are account settings that sync across devices. They change presentation only: the device keeps fetching the log so its MLS state stays current. The room's menu offers Archive, Mute and Leave, and for admins the management actions.

**Limits.** Version 1 caps rooms at 100 member devices, counting leaves and reserved places, enforced by the membership rules above and checked first by the admin's device. An invitation is refused with *This room is full* when the remaining capacity is smaller than the invitee's active device count, and the admin sees both numbers. A device linked after its account joined that finds the room full stays out, shows why, and joins when a place frees. Dead leaves count, which gives members a reason to prune them. A compact leaf is about 8 KB, so a 100-device ratchet tree is about 800 KB in the log. Phase 0 measures commit, invitation, GroupInfo and tree sizes and Worker cost at that size, and lowers the cap if they miss the gates.

## Delivery phases

Each phase ends with the app working end to end, even where a later phase replaces part of it. Phases 1 and 2 run without Cloudflare, so the identity and handshake work can be tested with the current system test topology. From phase 3 the system test topology runs `workerd` with the real Worker build. The web client cannot create an account, so it is unusable between phases 1 and 4; no compatibility is needed, so this is acceptable.

### 0. Protocol specification and crypto foundation

- Write `docs/protocol/` with exact encodings, contexts, transcripts, state machines and test vectors for certificates, membership rosters, freshness statements, the session handshake, linking, grants, grant requests, envelopes, invitations, the block list, account closure, the compact MLS credential, room roles, room extensions, room material (rejoin material and removal receipts) and log entry wrapping.
- Create `rust/telepathy-protocol` with the suite, canonical encoding, the RFC 10073 adapter, X-Wing, HKDF derivations and BIP-39 phrases. No networking or storage; it builds for native, browser WASM and the Worker target.
- Check RFC 10073, FIPS 204 and X-Wing vectors, and cross-check the composite adapter against a second ML-DSA implementation. Fuzz every decoder.
- Measure keygen, sign and verify in release builds on desktop, Android, iOS, a browser and a deployed Worker, with malformed and maximum-size inputs. Choose native ML-DSA or WASM in the Worker based on p99 CPU.
- Build an OpenMLS spike with the chosen suite on native and in a browser. It must prove four things: Telepathy can add and check the leaf countersignature on updates, commit paths and external commits; an external commit can carry Telepathy's join evidence and remove the committer's own stale leaf; custom group context extensions work; and a storage provider over the account store works in WASM, where OpenMLS's async storage needs `Send` futures that IndexedDB cannot give, so the browser uses an in-memory provider with transactional flushes. Pin the OpenMLS release and its draft code points.
- Extend the Cloudflare cost model with rooms.
- Send the mailbox encryption specification and the room construction for independent review, so the review runs in parallel with phases 1–5.

**Exit.** Vectors pass on all targets and malformed inputs are rejected. The OpenMLS spike passes all four checks, or the private-use composite signature scheme is scheduled before phase 8. Recorded measurements meet these gates:

- A cold session handshake verifies in under 50 ms p99 on a mid-range Android phone and in a browser.
- Worker ingress stays under 5 ms CPU p99 for the largest valid request.
- A first mailbox message fits in 32 KiB.
- A 100-device room's commit with an update path stays under 64 KiB, an invitation under 8 KiB, and its GroupInfo with the ratchet tree under 1 MiB.
- One year of handshake entries for a busy 100-device room stays within a storage budget the cost model names, and the cost model includes every recurring item listed under Budget and limits.

If a gate misses, the plan records the change made in response, such as a lower room cap.

### 1. Accounts, devices and local storage

- Add the Rust account store (SQLCipher on native, IndexedDB on web) with one database per account, and move accounts, contacts and settings out of Flutter preferences.
- Create an account on a native device: seed, recovery phrase screen that requires the user to enter words from the phrase before the account exists, account root, the main device's own certificate, membership roster version 1 and a freshness statement. Restoring a phrase rebuilds the account locally; full recovery against the directory lands in phase 4.
- Replace `Profile` and `ProfilesController` with accounts, keeping several accounts per install and the prepared identity switch, now switching accounts. Fence callbacks so events from the previous account, including video state, are dropped after a switch. Update startup in [main.dart](../../lib/main.dart). Delete `set_identity(Vec<u8>)`, `generateKeys` and Peer ID validation.
- Replace `Contact` with account contacts: account ID, pinned root key, cached roster, nickname and volume. Add full contact cards as QR codes and links, safety numbers, the roster-fork warning with its two actions, and removing a contact with its separate history question. Add the block list and lockdown setting to the account store, applied to session admission from the start.
- Update the CLI (`create_account`, `restore_account`, `export_contact_card`, `add_contact` with a card) and the system test variables from `peer_id` to `account_id` and `contact_card`.

**Exit.** Creating, restoring, switching and deleting accounts works on native platforms. Contacts survive restart. Tests cover a corrupt phrase, a wrong-checksum phrase, an unconfirmed phrase, two accounts on one install, a missing secure storage key, a mistyped account ID rejected before any request, and a blocked contact's handshake refused.

### 2. Authenticated sessions

- Switch to `telepathy/session/3` and add the handshake to all three connection paths before candidate handoff and `initialize_session`. Remove the `remote_id()` contact lookup in [connect.rs](../../rust/telepathy-core/src/internal/session/connect.rs) and the placeholder room contact in [bootstrap.rs](../../rust/telepathy-core/src/internal/session/bootstrap.rs). Add the accept limits to the manager iteration.
- Add privileges to sessions and check them in negotiation.
- Index sessions by account in the directory and keep glare on endpoint keys. Introduce `CallKey(account, call_id)` with per-device attempt leases across the call slot, prompts, offer continuity and the manager's dial queue, keeping `offer_id` as the per-connection continuity token. Version 1 has one attempt per call.
- Exchange roster links and freshness statements during the handshake, revalidate sessions when a roster changes or expires, and renew the freshness statement on the main device weekly with warnings on linked devices and contacts. Renewal lands here so that a phase 2 build does not expire after 60 days.
- Until phase 8, rooms hash member account IDs instead of endpoint keys, and admission requires that a room member also be a contact of the user or a room the user joined. Until phase 3, accounts resolve from full contact cards and peers.

**Exit.** Integration tests admit a valid pair in both directions and reject the following:

- a wrong expected account;
- a certificate for another endpoint;
- a revoked device;
- an expired freshness statement;
- a rolled-back roster, a forked roster, and a lower-epoch roster (ignored, with no warning);
- one bad signature component;
- a stripped suite and a reflected role;
- a proof replayed on another connection;
- an unknown account, with no signature or directory request made;
- an oversized frame, a stalled handshake, and a flood of handshakes over one relay.

A newly linked device reaches a contact whose cached roster predates it, with the directory down. A room-only peer cannot place a direct call. State-machine tests with two synthetic device attempts show winner-only release and cancel. Existing glare, room and call race tests pass with account contacts. A system test calls between two accounts.

### 3. Directory service and account resolution

- Build the Worker, `AccountDirectory`, the KV `AccountWatermark`, request authentication, grants, and the roster, creation, privacy and closure routes, with edge caching for roster heads that is checked against the watermark on every read, and a WAF rate rule. Add `workerd` and a KV namespace to the system test topology and a Wrangler deployment job.
- Add the directory client, the roster cache and refresh policy, and the dial planner. Presence arrives with the mailbox in phase 6; until then the dial order uses session history.
- Report account-level states to Flutter: resolving, dialing a device, connected to a device, unavailable, roster expired, roster conflict, account closed, service unavailable. Report a contact's authority epoch change as a notice.

**Exit.** System tests cover a contact added by account ID alone, a directory that is unreachable while a cached roster is valid, a directory that refuses a rolled-back roster after a simulated restore, from the object and from a cached copy, until the main device repairs it, a closed account serving its tombstone to a contact, a directory rejection of a stale or forged roster, and a blocked account's deposits, introductions and prekey claims accepted and dropped with the sender seeing *sent*. Measured requests, rows and CPU per route are recorded. Failover to a second device is tested in phase 4, once accounts can have two devices.

### 4. Device linking and recovery

- Build `telepathy/link/1`, QR linking in both display directions, account confirmation on the new device, enrollment with the possession signature, the link bundle, resumption and automatic revocation of an enrollment that does not resume.
- Add unlinking, self-unlink, revocation with retried mailbox shutdown, account sync key rotation, and full recovery with the authority epoch, the screens that state what recovery revokes and rooms that will need a fresh invitation, and the alert for unannounced rosters. Kept devices ask the user once to confirm a recovery they performed. Add the new-account announcement and account closure, including the wipe on linked devices.
- Add the account-state backup: hourly coalesced uploads from the main device, restore during recovery, grant re-issue to restored contacts, and the request window when the backup is missing or stale.
- Add cross-device account glare and the delivery dial policy for messages.
- Add linked device management to settings, and the web client's linked-only setup.
- Add a browser harness to the system tests: Chromium driven by Playwright against the Flutter web build, linked to a native CLI main device through a relay.

**Exit.** System tests cover the following:

- Linking a desktop and a web client to a main device, with the code shown on either side.
- Dialing the account and reaching the linked device while the main device is offline.
- Two accounts calling each other from different device pairs and converging on one call.
- Revoking the linked device and observing its sessions closing.
- Recovering the account on a new device and seeing the old main device's later rosters ignored.
- Recovering with no linked device kept: contacts, settings and rooms return from the backup, a contact who sends a message reaches the recovered account, and a contact added after the last backup reaches it through Requests.
- Rejecting a backup upload with a lower version or no root signature.
- The main device staying offline until expiry, with warnings shown on the linked device.
- Rejecting a reused or expired link secret, a reflected MAC, a link code opened from outside the linking screen, and a new device declining an unexpected account.
- A new device that never acknowledges the link bundle: nothing is published, both devices show the failure with a retry, and no contact can dial the new device.
- Recovering from a main device that is still present, with the warning shown first and the old device revoked afterwards; a recovered account listing the rooms that need a fresh invitation; a new account announcing itself to the old account's contacts; and a closed account walking an owned room through transfer, leaving every room, and wiping a linked device with the closure notice.
- A web client reloading with its IndexedDB state, and two open tabs sharing one runtime.

A web client cannot create an account or become main.

### 5. Persistent 1:1 messages over direct sessions

- Add conversations, messages, per-device outbox entries, receipts and the message API in Rust, independent of calls. Remove the chat path through the call port and `ProtocolMessage::Chat`, and define stream dispatch so the message stream, control stream and video streams coexist on one session.
- Add own-device sync between online devices, history transfer during linking, and dialing every recipient device for delivery.
- Rewrite `ChatController` and the chat widgets to read conversations from Rust. Add CLI commands and events for messages.

**Exit.** Messages persist across restarts and calls. Tests cover a crash before and after acknowledgement, a lost acknowledgement, duplicate and reordered delivery, conflicting content under one ID, a recipient offline (queued until a session opens), a message from one device appearing on the sender's other device, two browser tabs, and history transfer merging with live messages without duplicates.

### 6. Mailbox and offline delivery

- Build `DeviceMailbox`, deposits, introductions, invitations, grant requests, the block list and lockdown enforcement, denied grants, sync, acknowledgement, expiry and re-deposit, presence and the hibernating WebSocket. Build prekeys and claims in `AccountDirectory`.
- Implement the reviewed mailbox encryption protocol.
- Fan out to every device of the recipient and the sender's other devices. Move account sync to the mailbox, with sibling catch-up for a device back after the retention window. Add R2 attachments after inline delivery is stable.
- Sync every account on an install in the background over HTTPS, including accounts that are not active in the UI, so their mail does not expire and a main device renews its freshness statement. Record each device's last sync day and prompt for revocation of devices idle for 45 days.

**Exit.** A recipient device that has uploaded prekeys goes offline. A sender who has never had a session with it deposits a first message and goes offline. The recipient comes back, and later the sender sees *delivered*. Tests cover:

- prekey exhaustion and the last-resort key;
- a prekey bundle spliced onto another account's certificate;
- two senders claiming at once, and simultaneous session starts;
- partial fan-out and retry;
- a revoked recipient device, a blocked contact's deposits refused with the sender seeing *sent*, a removed contact's later message landing in Requests, an introduction refused in lockdown mode, and a voided grant generation;
- a lapsed grant restored by a grant request, with the queued mail then delivered;
- a full mailbox, an expired envelope re-deposited, and a device back after 45 days catching up from a sibling;
- a replayed envelope, and a message arriving both directly and from the mailbox;
- crashes around ratchet persistence;
- loss, reordering and compromise recovery;
- an entry stalled for 24 hours showing *delivery stalled* and recovering on retry, and a removed contact's message sent as a request after an unanswered grant request;
- quota exhaustion, after which mail stays queued with its reason and rooms pause, without losing queued mail.

Measured cost per operation matches the model within 50 percent.

### 7. Mobile push

- Register FCM on Android, and FCM with APNs forwarding on iOS for message wakeups. Store tokens in the mailbox.
- The mailbox sends a coalesced silent wakeup when mail stays unacknowledged past a short delay.
- Calls use the call invitation route: the caller records a signed, expiring invitation with its account-level call ID, and the mailbox wakes the device with a high-priority FCM message on Android and a PushKit VoIP push on iOS, which the app must report to CallKit at once. A cancel removes the invitation and sends a cancel push.
- Push the main device to renew its freshness statement when renewal is due.
- Notifications carry no content.

**Exit.** Backgrounded iOS and Android devices receive messages and calls in staged tests, including Doze. Tests cover answering, the caller cancelling before an answer, a stale invitation after expiry, and renewal from a backgrounded main device. An iOS app that the user force-quit receives no message wakeups until opened, then catches up on all queued mail.

### 8. Rooms on MLS

- Build room genesis, the compact credential and countersignature, room extensions, roles with the owner, `RoomLog` with entry wrapping, the log authority key and per-device tokens with classes and self-revocation, invitations with accept and decline, GroupInfo publication under invitation and rejoin keys after selection, external commits for one's own and invited devices with the resync pre-shared key, revoked leaf removal with carried evidence, the public-check selection rule with capacity, concurrent-admin settlement, transparent rejoin, rejoin material, removal receipts, the log authority key rotation and room closure.
- Room messages through the room log, with coalesced wakes, the direct fast path and configurable retention. Leave, removal notices, removal from live calls, archive and mute. Exchange log heads and epoch authenticators over sessions. Room calls announced by room message. Remove member-hash room identity and room details sharing, replace them with room invitations, and update the room handshake and the Flutter room model to check MLS membership.

**Exit.** Tests cover the following:

- Creating a room, and inviting a contact with two devices while one is offline, with the sibling joining once it returns.
- Inviting a non-contact through an introduction; an invitation delivered, retried after a full mailbox, accepted on one device, declined, and expired; an invitation refused by lockdown mode and by the block list.
- Removing a member who is offline for several days, who then learns who removed them from the revoked-token response; a removed member dropped from a live room call; a member leaving from one device with an offline sibling learning it.
- An owner who cannot be removed or demoted by another admin, ownership transferred, and an owner and a last admin refused Leave until they hand over.
- Two admins renaming at once, inviting the same account at once, and removing each other, with every client converging on the same commit and each loser told the outcome; a transfer offer accepted and one declined.
- Members holding different roster versions still selecting the same commit.
- An invalid commit skipped by every member.
- A commit with garbage path secrets for one member, who rejoins.
- A newly linked device joining by external commit, and a revoked device's leaf removed with evidence.
- A device back after 60 days catching up on handshake entries without rejoining, and one back after the handshake retention rejoining transparently with its stale leaf replaced.
- Retention set to one minute and to 30 days, applied to entries logged after the change; archiving and muting with the log still fetched.
- An invitation refused at the 100-device cap with both counts shown, two invitations racing for the last place with the loser told, and a later linked device joining once a place frees; a resync without the rejoin pre-shared key rejected by every member; a removed admin's old log authority key refused after rotation; a removed device reading its removal receipt after the entry was pruned; a room closed by its last member showing *Room closed* to a pending invitee.
- A removed member's late message discarded, and a member whose freshness statement expired still messaging, calling and administering the room.
- A new member without old history.
- A service that serves different logs to two members, detected through epoch authenticators.
- A three-member room call.

Measured requests, rows and duration per room message stay within the budget for a 100-device room. The room system tests run against MLS rooms.

### 9. Several online devices and scale (follow-up)

- Stagger dials and ring every reachable device under one call ID, with one winner and cancels to the rest. Test two devices accepting at once, a late cancel and a sibling disconnecting without losing the winner. Move an active call between one's own devices.
- Move rooms to a hybrid-signature MLS suite once one is defined, keeping room IDs and history across the change with an MLS ReInit.
- Add typed pairing codes once a post-quantum PAKE is standardized. Revisit key transparency for rosters and deniable authentication.

## Code that changes

| Area | Change |
| --- | --- |
| `rust/telepathy-protocol` (new) | Suite, encoding, signed objects, transcripts, envelopes, invitations. |
| `services/cloud` (new) | Worker, Durable Objects and the KV watermark, including the privacy settings, account closure, block-list and lockdown enforcement, room material and the room log's token classes. |
| [runtime/endpoint.rs](../../rust/telepathy-core/src/internal/runtime/endpoint.rs), [runtime/intent.rs](../../rust/telepathy-core/src/internal/runtime/intent.rs) | The device endpoint key comes from the account store; desired runtime holds an account; two ALPNs. |
| [runtime/manager/iteration.rs](../../rust/telepathy-core/src/internal/runtime/manager/iteration.rs) | Accept limits before spawning workers. |
| [runtime/peer_crypto](../../rust/telepathy-core/src/internal/runtime/peer_crypto/mod.rs) | Unchanged policy, applied to both ALPNs. |
| [session/connect.rs](../../rust/telepathy-core/src/internal/session/connect.rs), [session/bootstrap.rs](../../rust/telepathy-core/src/internal/session/bootstrap.rs), [session/idle.rs](../../rust/telepathy-core/src/internal/session/idle.rs) | Handshake before admission, account resolution, the dial planner and stream dispatch. |
| [session/negotiation](../../rust/telepathy-core/src/internal/session/negotiation/mod.rs) | Privilege checks with blocked accounts refused; account-level call IDs. |
| [directory](../../rust/telepathy-core/src/internal/directory/mod.rs), [call/slot.rs](../../rust/telepathy-core/src/internal/call/slot.rs) | Account index over device sessions, aggregated availability, account call ownership with per-device attempts. |
| [messages.rs](../../rust/telepathy-core/src/internal/messages.rs) | Handshake and message stream frames; `Chat` removed. |
| [call/chat.rs](../../rust/telepathy-core/src/internal/call/chat.rs), call controller | Chat leaves the call. |
| [room](../../rust/telepathy-core/src/internal/room/mod.rs) | Account-ID hash in phase 2; MLS rooms with roles, invitations, leave, removal notices, archive, mute and retention in phase 8. |
| [types.rs](../../rust/telepathy-core/src/types.rs), [flutter.rs](../../rust/telepathy-core/src/flutter.rs), [native.rs](../../rust/telepathy-core/src/native.rs) | Accounts, contacts, devices, conversations and rooms across FRB and the native API. Regenerate bindings with the frb-bindings skill. |
| `rust/telepathy-cli` and [CLI.md](../CLI.md) | Account, linking, message and room commands and events. |
| [main.dart](../../lib/main.dart), `lib/models`, `lib/controllers`, settings, contacts, chat and room widgets | Startup, accounts, linked devices, contact cards, Requests, blocking and lockdown, account closure, persistent chat, and rooms with invitations, leave, archive, mute and retention. |
| `system-tests` | `workerd` service, a Chromium harness for the Flutter web build, account variables, linking, offline mail and MLS room scenarios. |

## New concepts

Added to [CONCEPTS.md](../CONCEPTS.md) as each phase lands: Account, Account ID, Recovery Phrase, Main Device, Linked Device, Device Certificate, Roster, Authority Epoch, Contact Card, Safety Number, Session Authentication, Session Privileges, Dial Plan, Presence Hint, Delivery Grant, Introduction, Request, Block List, Lockdown Mode, Account Closure, Mailbox, Outbox, Conversation, Account Sync, Account Backup, Freshness Statement, Call Key, Retention, Room ID, Room Roster, Owner, Admin, Invitation, Room Log, Room Access Token, Rejoin Key, Archive, Mute, Telepathy Credential. Room is redefined as a persistent group with its own identity when phase 8 lands. Peer ID and Room Details are removed when their phases land.

## Risks

| Risk | Mitigation |
| --- | --- |
| Post-quantum crates are young and unaudited | Vectors, a second implementation in tests, fuzzing, one internal interface to swap providers, and review before phase 6. |
| Telepathy's own mailbox protocol has a flaw | Independent review of a written specification before code, compromise tests, and a suite ID that allows replacement. |
| Free plan limits | Edge-cached roster reads, a capped pilot, measured cost per operation in every phase, and the $5 plan before limits are near. |
| Main device offline for weeks | Weekly renewal, push-triggered renewal, warnings on linked devices and to contacts, a 60-day freshness lifetime, and queued mail that waits for renewal. Contacts lose reach to the account until it returns; rooms are unaffected. |
| Seed theft | Documented limit, alerts on unannounced rosters, a recovery notice to contacts, the new-account announcement and account closure as the response. |
| A room loses its owner | Stated limit. Authority belongs to accounts, so the owner keeps the role and cannot be replaced; other admins keep managing, and a room with no other admin keeps working for messages and calls. |
| Invitation and introduction spam | Consent before any leaf is added, per-sender and per-recipient limits, Requests with Block, lockdown mode, the block list, and a WAF rule. |
| Devices away for weeks or months | 30-day mailbox retention with re-deposit, sibling catch-up, a year of handshake entries and transparent rejoin, so absence costs at most old messages. |
| A Durable Object restore rolls back a roster | The account watermark in KV, written before every publish and checked on every roster read including cache hits, refuses the stale head until the main device repairs the chain, so a revoked device is not resurrected. |
| Composite signatures are slow on low-end phones or in the browser | Certificate caching by digest, phase 0 benchmarks, and `aws-lc-rs` on native if needed. |
| iOS background limits | Push tests on real devices; mail stays queued until the app runs. |
| MLS suite and OpenMLS maturity | The PQ suites are an Internet-Draft and OpenMLS 0.10 is a release candidate. Pin versions, run the phase 0 spike in a browser, and keep room IDs stable so a suite change is an MLS ReInit. |
| Room ordering through one service | Commit selection depends only on the log, a member that cannot process the selected commit rejoins, and epoch authenticators exchanged over sessions detect a service that serves different logs. |
| Cloudflare quota exhaustion | Coalesced wakes, edge caching, a WAF rule, the paid plan for any outside pilot, and clear *queued* and *waiting for the service* states when the service refuses requests. |

## Research

Planning research is summarized here.

- Signal: [device linking and history transfer](https://signal.org/blog/a-synchronized-start-for-linked-devices/), [Sesame](https://signal.org/docs/specifications/sesame/), [PQXDH](https://signal.org/docs/specifications/pqxdh/), [SPQR](https://signal.org/blog/spqr/).
- [WhatsApp security whitepaper](https://www.whatsapp.com/security/WhatsApp-Security-Whitepaper.pdf): companion device certificates and signed device lists. [Matrix cross-signing](https://spec.matrix.org/latest/client-server-api/#cross-signing). [Keybase per-user keys](https://book.keybase.io/docs/teams/puk).
- [RFC 10073](https://www.rfc-editor.org/rfc/rfc10073.html) composite ML-DSA, [FIPS 204](https://doi.org/10.6028/NIST.FIPS.204), [X-Wing](https://datatracker.ietf.org/doc/html/draft-connolly-cfrg-xwing-kem-11).
- iroh: [connection exporter](https://docs.rs/iroh/1.6.0/iroh/endpoint/struct.Connection.html#method.export_keying_material), [address lookup](https://docs.iroh.computer/connecting/dns-address-lookup), [pkarr packet limits](https://docs.rs/iroh-dns/1.7.0/iroh_dns/pkarr/struct.SignedPacket.html). A pkarr packet cannot hold a composite signature, so the directory is authoritative and pkarr stays an address lookup.
- Cloudflare: [Durable Objects limits](https://developers.cloudflare.com/durable-objects/platform/limits/) and [pricing](https://developers.cloudflare.com/durable-objects/platform/pricing/), [WebSocket hibernation](https://developers.cloudflare.com/durable-objects/best-practices/websockets/), [ML-DSA in Workers](https://blog.cloudflare.com/workers-ml-kem-ml-dsa-support/).
- Rooms: [RFC 9420](https://www.rfc-editor.org/rfc/rfc9420.html), [RFC 9750](https://www.rfc-editor.org/rfc/rfc9750.html) on delivery services, [MLS PQ suites](https://datatracker.ietf.org/doc/html/draft-ietf-mls-pq-ciphersuites-08), [OpenMLS ML-DSA in the libcrux provider](https://github.com/openmls/openmls/issues/2169).
