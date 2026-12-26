# SEC-028 — Pasted room details allow unbounded member cardinality and per-member UI, persistence, and dial work

**Final status (2026-12-22): fixed.** The core refuses a room of more than 256 members. Branch: `security-3-content`. Regression test: `a_room_over_the_member_limit_is_refused` in `rust/telepathy-core/tests/core_integration_test/room/lifecycle.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood medium: An attacker only needs to deliver a crafted room invitation through an ordinary text channel, but the victim must paste it and explicitly create and join the room for the full effect.; impact low: The source and red test establish unbounded per-member work and persistent state on one importing device, with up to ten consecutive failed connection attempts per selected target before exhaustion. No device outage, cross-user service disruption, data exposure, or external resolver traffic was demonstrated.) |
| Confidence | high: Every retained source hop was re-read at its current lines, and the real public API failed the max-plus-one security assertion in 0.521 seconds using 1,025 valid dummy keys. The record reflects the new consecutive-failure retry accounting and excludes unmeasured deployment effects. |
| Fingerprint | `room/join:unbounded-member-cardinality-from-pasted-room-details` |
| Review chain | reproduced by Kimi k3.1-pro (v45) → final check by GLM 5.4 (f141) |
| Coverage units |  |

## Where the defect is

**Root cause.** No shared maximum room-member count is enforced at any trust boundary. parseRoomDetails loops over the entire peerIds array, _pasteRoomDetails validates and retains every unique valid ID, ProfilesController.addRoom stores and persists the complete list, and TelepathyHandle::join_room forwards it to RoomJoins::join. RoomJoins parses every valid string, RoomRegistry hashes and retains the full set, and RoomDialScheduler allocates state for every selected target. UI deduplication, four-way dial concurrency, cancellation, and the consecutive-failure retry ceiling limit duplicates, rate, and per-peer failures but do not limit attacker-chosen unique cardinality or aggregate work. Commit e330d08f95a6d6794cde74ea4b3af31004af153f changed retry accounting for successful sessions without adding a cardinality bound.

**Intended behaviour.** A documented finite room-member maximum should be enforced consistently at the clipboard/parser boundary and again at the core join boundary before hashing, allocation, room-state publication, or dial creation. Oversized input should be rejected as a whole with a visible error and without taking the room call slot; persisted oversized records should not be loaded. The regression test uses 1,024 members as the concrete maximum and requires 1,025 valid members to be rejected.

### Trace
- **entrypoint** `lib/widgets/contacts/add_entry_dialog.dart` (397) — Reads attacker-supplied shareable room-details JSON from the clipboard and passes it to parseRoomDetails.
- **propagation** `lib/core/utils/room_format_utils.dart` (31) — Iterates over every peerIds entry and checks only string type and non-empty content. There is no count limit.
- **propagation** `lib/widgets/contacts/add_entry_dialog.dart` (412) — Validates every ID and retains every unique valid ID at lines 419-427. The build method creates one _MemberChip per retained ID at lines 540-550.
- **propagation** `lib/controllers/profiles_controller.dart` (285) — Copies and hashes the complete list, stores it in the profile, and schedules the full room map for JSON persistence.
- **propagation** `lib/widgets/contacts/room_widget.dart` (188) — Passes target.peerIds unchanged to telepathy.joinRoom when the user presses the room call button.
- **propagation** `rust/telepathy-core/src/internal/room/join.rs` (83) — Parses every supplied member string and keeps every valid key without a cardinality check.
- **propagation** `rust/telepathy-core/src/internal/room/registry.rs` (98) — Hashes all members and collects them into an authorization HashSet. Publication copies the complete slice into RoomState.peers at lines 391-398.
- **propagation** `rust/telepathy-core/src/internal/room/registry.rs` (233) — Rebuilds a HashSet containing every stored member ordered above the local peer, approximately half of a random member set.
- **propagation** `rust/telepathy-core/src/internal/runtime/room_dials.rs` (97) — Inserts one RoomDialState per desired peer. take_ready permits four in flight and the check at line 141 permits up to ten consecutive failed attempts, resetting failures after a live session.
- **sink** `rust/telepathy-core/src/internal/session/connect.rs` (130) — Each scheduled attempt calls endpoint.connect for an attacker-selected member key through the configured address lookup.

### Evidence
- `lib/core/utils/room_format_utils.dart` (31) — The parser appends every valid string in peerIds without checking the array length.
- `lib/widgets/contacts/add_entry_dialog.dart` (412) — Every pasted ID is validated, lines 419-427 retain all unique valid IDs, and lines 540-550 create one chip per ID.
- `lib/ui/components/tp_dialog.dart` (68) — Dialog content uses SingleChildScrollView, so the member Wrap eagerly lays out its complete child list rather than virtualizing it.
- `lib/controllers/profiles_controller.dart` (285) — addRoom retains the complete peer list and schedules persistence. _saveRoomsFor JSON-encodes every room at lines 677-702.
- `lib/models/room.dart` (17) — Room.fromJson re-creates the complete peer list and re-hashes it through roomHash when persisted rooms load.
- `rust/telepathy-core/src/internal/room/join.rs` (83) — member_strings is consumed with filter_map over the entire vector, preserving every valid key with no maximum.
- `rust/telepathy-core/src/internal/room/registry.rs` (98) — begin_join hashes and collects all members. RoomState.peers is a Vec, and publish copies all members into it at line 392.
- `rust/telepathy-core/src/internal/runtime/room_dials.rs` (97) — reconcile inserts state for every desired peer. Concurrency is four at line 10, and take_ready stops a target after ten consecutive failed launches through the check at line 141.
- `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (181) — reconcile_room_dials runs after room reconcile notifications and each one-second timer tick, with the call at line 188 rebuilding attacker-sized desired state.
- `rust/telepathy-core/src/internal/session/connect.rs` (130) — Each room dial reaches endpoint.connect. Failures emit Inactive at lines 154-157 after Connecting was emitted at lines 110-117.
- `lib/widgets/call/room_details_widget.dart` (39) — The active-room panel scans all room peer IDs at lines 39-41 and creates one MemberStatusChip per offline member at lines 149-154 on each rebuild.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_room_cardinality.rs` (38) — The integration test calls the real public join_room API with 1,025 distinct valid dummy keys and requires rejection. The current run failed because join_room accepted all 1,025 members.

## Mechanism

A remote inviter can place an arbitrary number of syntactically valid peer IDs in shareable room-details JSON. The clipboard parser, add-room form, persistence layer, and join APIs still impose no member-count limit. After the victim pastes the details, the form constructs a chip per unique ID. Creating and joining the room retains the full set and schedules dial state for every member ordered above the local key. Four dials may be in flight, and a target exhausts its budget after ten consecutive failed attempts, with a live session now resetting that budget. Those controls do not bound member cardinality or aggregate work. The current red integration test demonstrates that the public join_room API accepts 1,025 distinct valid members. This validation did not measure device outage or external resolver traffic, so the demonstrated impact is attacker-sized UI, storage, hashing, and connection work on the importing user device.

## Reproduction (fails on current master)

- Test: `sec_room_cardinality::sec_room_member_cardinality_is_bounded`
- Files: `rust/telepathy-core/tests/core_integration_test/main.rs`, `rust/telepathy-core/tests/core_integration_test/sec/sec_room_cardinality.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_room_member_cardinality_is_bounded)'
```

- Native interface and input: An unauthenticated remote inviter supplies shareable room-details JSON containing a large unique set of valid dummy peer IDs; the importing victim's UI and core process that set under the victim's identity.

- Payload / fixture: `Room-details JSON with nickname x and a peerIds array containing 1,025 distinct syntactically valid dummy iroh public keys, including the local dummy identity.`

Observed result: FAIL in 0.521 seconds at sec/sec_room_cardinality.rs:38: join_room accepted 1,025 valid members; rooms larger than 1,024 members must be rejected before room state and dial fan-out are created. The client emitted shutdown complete before the assertion.

## Conditions

- The attacker needs no Telepathy account, contact status, or room membership; they need only a separate channel through which to deliver room-details text to the victim.
- The victim must paste the room details to trigger parser and add-form work, then create the room and press its call button to trigger persistence and outbound dial work.
- The member IDs must be distinct and syntactically valid to survive UI deduplication and Rust parsing; the reproduction uses 1,025 generated dummy public keys including the local dummy identity.
- The reproduction uses the integration harness's in-process relay and in-memory address lookup. Production connection attempts use the configured lookup, but external resolver traffic was not measured or relied on for the verdict.

## Suggested fix

Choose and document one maximum room-member count and enforce it at the last trusted boundaries before work begins. Reject oversized peerIds in parseRoomDetails and ProfilesController.addRoom/loadRooms, show a form error instead of building member chips, and enforce the same limit in TelepathyHandle::join_room_with_operation before RoomJoins parses or RoomRegistry hashes the list; mirror the check in room_hash so frontend hashing cannot bypass it. Add a specific oversized-room error, preserve the existing valid-room path at the boundary, and keep the committed max-plus-one integration test together with parser, persistence, and call-slot regression tests.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
