# SEC-034 — Foreign-owned entries at the shared system-test lock path can persistently deny runs

**Final status (2026-12-22): fixed.** The launchers lock a file under the home directory. Branch: `security-11-tooling`. Regression test: `test_launchers_lock_a_file_only_their_user_can_replace` in `system-tests/tests/test_namespace_runner.py`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: Exploitation requires another local account and a victim running the harness with an unset or shared XDG_RUNTIME_DIR; single-account CI runners do not expose this boundary.; impact low: The demonstrated effect is persistent denial of the local system-test wrapper until privileged cleanup. It does not affect a deployed Telepathy service, and no file truncation or code execution was demonstrated.) |
| Confidence | high: Both original source paths directly show the shared fallback and unverified open, the real local wrapper failed on the foreign entry again at 932bdfc3, the unblocked control passed, and the new browser/run.sh site repeats the pattern verbatim. Confidence applies only to the denial variant recorded here. |
| Fingerprint | `system-tests/run-privileged.sh:discovery-lock-file-in-shared-tmp-without-owner-binding` |
| Review chain | reproduced by Kimi k3.1-pro (v37) → final check by Kimi k3.1-pro (f147) |
| Coverage units |  |

## Where the defect is

**Root cause.** The lock pathname has a fixed basename in a fallback directory writable by other local accounts. Both wrappers open it with a truncating, symlink-following shell redirect and trust the resulting inode without checking its type or owner. There is no trusted-directory or per-principal binding to stop another account from supplying the filesystem entry.

**Intended behaviour.** System-test serialization should use a lock inode in a location controlled by the legitimate principal or a trusted system coordinator. An unrelated local account's directory entry must not be opened as the victim's lock or prevent the victim from starting a run.

### Trace
- **entrypoint** `system-tests/run-in-user-namespace.sh` (38) — The fixed name telepathy-system-tests.lock is placed under ${XDG_RUNTIME_DIR:-/tmp}; a local attacker can create that entry first when the selected directory is shared and writable.
- **propagation** `system-tests/run-privileged.sh` (37) — The privileged CI wrapper repeats the same unverified truncating open of the same fixed path (LOCK_FILE at line 36); a planted directory makes it fail under set -e at line 2 before sudo, topology or Compose.
- **propagation** `system-tests/browser/run.sh` (25) — Third site (938bc02c, PR #141): the browser runner repeats the same unverified truncating open of the same fixed path (LOCK_FILE at line 24). A planted directory makes the open fail under set -e (line 9) before the EXIT trap at line 41 is installed; a foreign-held inode makes flock -n 9 at line 26 fail and line 28 exit 2 before up.sh at line 45.
- **sink** `system-tests/run-in-user-namespace.sh` (39) — The redirect operates on the attacker-supplied entry without an owner or file-type check. A planted directory makes the open fail; set -e at line 2 then exits the wrapper with status 1 before discovery or Compose starts.

### Evidence
- `system-tests/run-in-user-namespace.sh` (38) — The local wrapper derives the predictable lock path from XDG_RUNTIME_DIR with a /tmp fallback.
- `system-tests/run-in-user-namespace.sh` (39) — The shell opens the path for writing and truncation before flock, with no regular-file or ownership validation.
- `system-tests/run-in-user-namespace.sh` (2) — set -e makes the failed lock-path redirect fatal to the victim invocation.
- `system-tests/run-privileged.sh` (36) — The privileged wrapper repeats the same fixed path and /tmp fallback.
- `system-tests/run-privileged.sh` (37) — The privileged wrapper repeats the same unverified truncating open.
- `system-tests/run-privileged.sh` (38) — flock is applied only after the unverified open; a foreign-held inode can also make the nonblocking lock fail.
- `docs/SYSTEM-TESTS.md` (100) — The lock exists to serialize Compose runs because the services bind fixed host ports.
- `.agents/skills/system-tests/SKILL.md` (169) — The documented task-capped invocation forwards an empty XDG_RUNTIME_DIR when none is set, selecting the /tmp fallback.
- `system-tests/tests/test_namespace_runner.py` (275) — The regression test constructs a root-owned mode-1777 shared directory containing a UID-65534-owned lock-path directory and verifies that the victim cannot remove it.
- `system-tests/tests/test_namespace_runner.py` (344) — The security assertion requires the real wrapper to reach the dummy namespace runner despite the foreign entry; current code fails here with exit 1 and Is a directory.
- `system-tests/browser/run.sh` (24) — LOCK_FILE="${XDG_RUNTIME_DIR:-/tmp}/telepathy-system-tests.lock": the browser runner (added by 938bc02c) derives the same predictable lock path with the /tmp fallback.
- `system-tests/browser/run.sh` (26) — flock -n 9 is applied only after the unverified open; a foreign-held entry makes the nonblocking lock fail and line 28 exits 2 with no cleanup, leaving the entry in place.
- `.github/workflows/browser-tests.yml` (62) — CI invokes system-tests/browser/run.sh on every pull request and push as the runner user (GitHub-hosted runners are single-tenant; the boundary matters on shared hosts).

## Mechanism

When XDG_RUNTIME_DIR is unset, both wrappers use /tmp/telepathy-system-tests.lock; a shared XDG_RUNTIME_DIR has the same problem. A different local account can pre-create a directory at that predictable pathname in the shared sticky directory. The shell's descriptor-9 redirect then fails before flock or Compose, and set -e terminates the victim with status 1. Sticky-directory ownership prevents the victim from removing the foreign entry, so subsequent runs remain denied until a privileged user cleans it up. This was reproduced with a nobody-owned directory in a root-owned mode-1777 scratch directory. The proposed symlink-truncation variant was not reproduced and is not part of this confirmed result. Re-verified at 932bdfc3 (master e6b42c33 merged): both wrappers are unchanged and the committed red test still fails at run-in-user-namespace.sh line 39 ('Is a directory') while the companion launcher control passes. A third site with the identical pattern was added by 938bc02c (PR #141): system-tests/browser/run.sh lines 24-26 open the same ${XDG_RUNTIME_DIR:-/tmp}/telepathy-system-tests.lock with exec 9> before flock -n 9, invoked from .github/workflows/browser-tests.yml line 62, so a fix that covers only the two older scripts leaves that site open. The symlink-truncation variant remains unreproduced and is not part of this confirmed result.

## Reproduction (fails on current master)

- Test: `test_sec_foreign_owned_lock_entry_does_not_deny_victim_run`
- Files: `system-tests/tests/test_namespace_runner.py`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true PYTHONDONTWRITEBYTECODE=1 python3 -m pytest -n 0 --test-iterations 1 system-tests/tests/test_namespace_runner.py::test_sec_foreign_owned_lock_entry_does_not_deny_victim_run --basetemp=$AUDIT_RUN/agents/v58/scratch/pytest-tmp-single -o cache_dir=$AUDIT_RUN/agents/v58/scratch/pytest-cache-single 2>&1 | tee $AUDIT_RUN/agents/v58/scratch/SEC-034-run.txt
```

- Native interface and input: A dummy second local account plants one filesystem entry in a scratch directory that models the shared sticky lock parent, before the victim invokes the real local wrapper.

- Payload / fixture: `A UID-65534-owned directory named telepathy-system-tests.lock inside a root-owned mode-1777 scratch runtime directory.`

Observed result: AssertionError: a foreign-owned entry in the shared lock directory denied the victim run: exit 1: $REPO/system-tests/run-in-user-namespace.sh: line 39: $AUDIT_RUN/agents/v58/scratch/pytest-tmp-single/test_sec_foreign_owned_lock_en2/shared-runtime/telepathy-system-tests.lock: Is a directory. Pytest reported 1 failed (2 reruns); the companion launcher control reported 1 passed in 0.25s.

## Conditions

- The attacker needs a separate unprivileged local OS account, not any Telepathy credential or remote peer access.
- The victim runs on a multi-account POSIX host with a shared writable lock directory, such as sticky /tmp selected when XDG_RUNTIME_DIR is unset or empty.
- The attacker creates a directory named telepathy-system-tests.lock before the victim opens the lock path.
- The persistent cross-account result requires sticky-directory ownership rules; the reproduced fixture used a root-owned mode-1777 directory and a UID-65534-owned entry.

## Suggested fix

Keep the lock out of directories writable by unrelated accounts. In system-tests/run-privileged.sh, system-tests/run-in-user-namespace.sh and system-tests/browser/run.sh, replace the /tmp fallback with a verified per-UID mode-0700 runtime directory; when serialization must span accounts, use an administrator-owned trusted lock location or coordinator instead. Open the lock without truncation or symlink following and validate the opened inode before flock. A post-open ownership check alone is insufficient because the open already has side effects and rejecting a foreign entry would leave the denial in place. Extend the committed test so the same foreign-entry fixture is driven through run-privileged.sh and browser/run.sh.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
