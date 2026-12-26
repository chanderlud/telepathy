# SEC-044 — Browser test runner accepts an unowned lock entry in shared /tmp

**Final status (2026-12-22): fixed.** Same change as SEC-034, in the browser launcher. Branch: `security-11-tooling`. Regression test: `test_launchers_lock_a_file_only_their_user_can_replace` in `system-tests/tests/test_namespace_runner.py`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood low: Exploitation is simple but requires a separate local account on a multi-user host where the victim lacks XDG_RUNTIME_DIR. Single-tenant hosted CI does not meet these conditions.; impact medium: One foreign filesystem entry persistently denies the browser test suite to the victim until privileged or attacker-side cleanup. The demonstrated effect is limited to test availability and does not affect deployed application data.) |
| Confidence | high: The source path is direct, and the committed fail-first test reproduced the exact cross-account denial through the real launcher while replacing external discovery and test commands with local dummies. |
| Fingerprint | `system-tests/browser/run.sh:discovery-lock-file-in-shared-tmp-without-owner-binding` |
| Review chain | found by GLM 5.4 (h46-ci-sys) → reproduced by Kimi k3.1-pro (v66) → final check by GLM 5.4 (f155) |
| Coverage units | `system-tests%2Frun-privileged.sh%23predictable%20lock%20file%20opened%20with%20output%20redirection%20in%20a%20shared%20%2Ftmp :: system-tests%2Frun-privileged.sh` |

## Where the defect is

**Root cause.** The lock has a predictable pathname in a shared writable directory and is opened with '>' before flock. The redirection accepts an existing foreign filesystem object without owner or type validation, and set -e turns an open failure into runner termination. flock cannot provide protection because it is reached only after this unsafe open.

**Intended behaviour.** The inter-run lock should reside in a directory owned by and writable only by the invoking user. Opening it should not follow or truncate a foreign entry, and a foreign entry in shared storage should not prevent a victim run. Legitimate overlapping runs by the same user should still be serialized by flock.

### Trace
- **entrypoint** `.github/workflows/browser-tests.yml` (62) — CI invokes system-tests/browser/run.sh as the runner user, and developers invoke the same script directly.
- **propagation** `system-tests/browser/run.sh` (24) — When XDG_RUNTIME_DIR is unset, LOCK_FILE names a fixed entry in shared /tmp, where another local user can create an entry first.
- **sink** `system-tests/browser/run.sh` (25) — The shell opens the unvalidated entry with output redirection. A foreign entry that cannot be opened terminates the script under set -e before flock, cleanup traps, discovery, or the browser tests run.

### Evidence
- `system-tests/browser/run.sh` (24) — The lock path falls back to a fixed filename in /tmp.
- `system-tests/browser/run.sh` (25) — Output redirection opens the path before any owner, regular-file, or link validation.
- `system-tests/browser/run.sh` (45) — Discovery starts only after the unsafe open and flock, so an open failure prevents the suite from running.
- `.github/workflows/browser-tests.yml` (62) — The affected script is the browser test workflow's test entrypoint.
- `system-tests/tests/test_browser_runner.py` (26) — The committed regression test constructs a temporary mode-1777 shared runtime directory and a lock entry owned by dummy UID 65534.
- `system-tests/tests/test_browser_runner.py` (59) — The test invokes the real browser launcher with a dummy child command and dummy discovery commands.
- `system-tests/tests/test_browser_runner.py` (79) — The security assertion requires the victim run to succeed despite the foreign lock entry and fails on current source.
- `system-tests/run-privileged.sh` (36) — The older privileged runner has the same lock-path pattern, confirming that a fix limited to the older sites would not cover this variant.
- `system-tests/run-in-user-namespace.sh` (38) — The namespace runner also has the same lock-path pattern and should share the remediation.

## Mechanism

system-tests/browser/run.sh falls back to the fixed path /tmp/telepathy-system-tests.lock when XDG_RUNTIME_DIR is unset, then opens that path with output redirection before checking its owner or type. Another unprivileged local user on a shared development or self-hosted runner host can pre-create a foreign entry at that name. The victim cannot remove the entry from a sticky shared directory, and every browser-runner invocation exits before discovery and the tests start. The local reproduction used a foreign-owned directory at the lock path and observed exit 1 with 'Is a directory'. The denial persists until the foreign owner or an administrator removes the entry.

## Reproduction (fails on current master)

- Test: `test_sec_browser_foreign_owned_lock_entry_does_not_deny_victim_run`
- Files: `system-tests/tests/test_browser_runner.py`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true SYSTEM_TEST_WORKERS=0 PIP_NO_INDEX=1 python3 -m pytest system-tests/tests/test_browser_runner.py::test_sec_browser_foreign_owned_lock_entry_does_not_deny_victim_run --test-iterations=1 --artifacts-dir=$AUDIT_RUN/agents/v66/scratch/pytest-artifacts --save-artifacts=none --basetemp=$AUDIT_RUN/agents/v66/scratch/pytest-tmp 2>&1 | tee $AUDIT_RUN/agents/v66/scratch/red-run.txt
```

- Native interface and input: A dummy unprivileged local user creates a directory at the victim's predictable lock pathname in a shared sticky directory. The victim then invokes the browser test runner as another UID.

- Payload / fixture: `A dummy UID-65534-owned, mode-0700 directory named telepathy-system-tests.lock inside a temporary mode-1777 runtime directory.`

Observed result: Pytest collected one item and reported '1 failed'. The failing assertion was 'AssertionError: a foreign-owned entry in the shared lock directory denied the victim run: exit 1: $REPO/system-tests/browser/run.sh: line 25: $AUDIT_RUN/agents/v66/scratch/pytest-tmp/test_sec_browser_foreign_owned0/shared-runtime/telepathy-system-tests.lock: Is a directory', followed by 'E assert 1 == 0'.

## Conditions

- The attacker needs a separate unprivileged local OS account on the same host, with no victim or repository privileges.
- XDG_RUNTIME_DIR is unset for the victim, so the script uses shared /tmp. The reproduction modeled its sticky ownership rules with a mode-1777 temporary directory.
- The attacker creates the predictable lock entry before the victim and retains ownership. The reproduction used a mode-0700 directory owned by dummy UID 65534.
- The affected deployment is a multi-user development or self-hosted runner host. A single-tenant GitHub-hosted runner does not provide the assumed cross-account attacker.

## Suggested fix

Use a lock directory owned by and writable only by the invoking user, such as a verified XDG_RUNTIME_DIR or a user-private state directory, and create it with mode 0700. Open the lock without following links or truncating existing contents, then retain flock for same-user mutual exclusion. Share the implementation across browser/run.sh, run-privileged.sh, and run-in-user-namespace.sh so all three sites enforce the same invariant.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
