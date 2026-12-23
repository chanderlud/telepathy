# SEC-026 — Pasted room details eagerly render unbounded members and nickname

**Final status (2026-12-22): fixed.** The form accepts 256 members and a name of 256 characters, and refuses text over 64 KiB before decoding it. Branch: `security-3-content`, `security-6-local-input`. Regression test: `room details that are too large are refused before they show` in `test/widgets/contacts/add_entry_dialog_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood medium: Any producer of copied plain text can supply the payload, but the victim must copy it and explicitly invoke Paste room details.; impact low: The demonstrated effect is attacker-scaled local UI allocation and rendering. The test does not establish a specific freeze duration, data exposure, or cross-profile effect.) |
| Confidence | high: The complete current source path is visible and the real dialog path again failed the committed security-property test with 257 chips and 257 nickname characters in v55. The baseline diff changes unrelated add-contact error handling only. Larger runtime stalls are not inferred. |
| Fingerprint | `lib/widgets/contacts/add_entry_dialog.dart:paste-room-details-unbounded-fields` |
| Review chain | found by GLM 5.4 (h43-flutter) → also reported by wave 10 hunters → reproduced by Kimi k3.1-pro (v41) → final check by GLM 5.4 (f144) |
| Coverage units | `Dart%20clipboard%20room%20import%20and%20attachment%20file-URI%20export :: other%20local%20applications%20and%20peer-saved%20files%20through%20the%20clipboard%20to%20persisted%20room%20state%20and%20external%20clipboard%20readers` |

## Where the defect is

**Root cause.** parseRoomDetails at lib/core/utils/room_format_utils.dart:20-43 checks JSON shape and nonempty strings but imposes no peerIds count or nickname length limit. _pasteRoomDetails at lib/widgets/contacts/add_entry_dialog.dart:397-429 performs only per-ID validation before copying complete values into form state, and build eagerly creates a _MemberChip for every retained ID in a Wrap at lines 540-554.

**Intended behaviour.** Reject oversized pasted room details with an inline error before per-member validation or form-state mutation. Enforce explicit member-count and nickname-length limits, such as the 256 used by the regression test, so clipboard content cannot create unbounded eager UI state.

### Trace
- **entrypoint** `lib/widgets/contacts/add_entry_dialog.dart` (399) — Clipboard.getData reads plain text supplied by whichever application or page produced the copied content; the click handler applies no aggregate size limit.
- **propagation** `lib/core/utils/room_format_utils.dart` (32) — The parser iterates every peerIds entry and returns the trimmed nickname without limiting member count or name length.
- **propagation** `lib/widgets/contacts/add_entry_dialog.dart` (412) — The strongest validation at lines 412-417 checks each peer ID individually. It does not bound the number of IDs or nickname length.
- **propagation** `lib/widgets/contacts/add_entry_dialog.dart` (419) — setState at lines 419-428 adopts the full nickname and every distinct, non-self peer ID into the form.
- **sink** `lib/widgets/contacts/add_entry_dialog.dart` (540) — The Wrap at lines 540-554 eagerly constructs one _MemberChip per retained peer ID, making widget construction and layout proportional to attacker-controlled cardinality.

### Evidence
- `lib/core/utils/room_format_utils.dart` (32) — The loop accepts every valid string in peerIds, and line 43 returns the nickname without aggregate bounds.
- `lib/widgets/contacts/add_entry_dialog.dart` (412) — Only per-ID validity is checked at lines 412-417 before the full parsed values are adopted at lines 419-428.
- `lib/widgets/contacts/add_entry_dialog.dart` (540) — Every retained peer ID produces a _MemberChip in an eager Wrap at lines 540-554.
- `lib/ui/components/tp_dialog.dart` (68) — The default dialog host uses SingleChildScrollView, which does not virtualize the member chips.
- `test/widgets/contacts/sec_paste_room_details_test.dart` (81) — The committed fail-first assertion requires at most 256 rendered members and 256 nickname characters. The v55 production-path rerun again produced 257 of each.

## Mechanism

A user who clicks Paste room details after copying attacker-supplied JSON still causes the app to accept every distinct peer ID and the full nickname, then construct one member chip per ID. Current source has no aggregate input, member-count, or nickname-length bound before eager rendering. The v55 widget rerun again adopted 257 members and 257 nickname characters after one paste. UI work and memory scale with attacker-controlled fields; no particular freeze duration is claimed. Persistence and joining require a separate Create Room action.

## Reproduction (fails on current master)

- Test: `sec_paste_room_details_enforces_member_and_name_limits`
- Files: `test/widgets/contacts/sec_paste_room_details_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/widgets/contacts/sec_paste_room_details_test.dart
```

- Native interface and input: The least-privileged attacker is the producer of text that the user copies, such as a web page, another local application, or a peer-provided file. The attacker controls the JSON fields but cannot click the victim's Paste button.

- Payload / fixture: `jsonEncode({'nickname': 'x' repeated 257 times, 'peerIds': ['peer-0' through 'peer-256']}) using only dummy identities`

Observed result: The v55 test failed at line 81 with Actual: (int, int):<(257, 257)> against two lessThanOrEqualTo(256) matchers and the reason clipboard imports must not create unbounded eager UI state. One paste therefore rendered all 257 member chips and retained all 257 nickname characters.

## Conditions

- The victim must copy attacker-provided room-details text and click Paste room details in the Add Room form; no persistence or network action is required for the demonstrated rendering effect.
- The clipboard must contain a JSON object with a nonempty nickname and peerIds list whose entries pass the configured per-ID validator; exceeding either aggregate limit triggers the defect.

## Suggested fix

Define shared import limits for member count and nickname length. In parseRoomDetails, reject an oversized peerIds list before iterating it and reject an oversized trimmed nickname before returning; alternatively return a structured error so _pasteRoomDetails can show a specific inline message. Keep the committed widget test as the regression check and enforce the same invariants at other room-creation or persistence boundaries if those paths can bypass the paste parser.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
