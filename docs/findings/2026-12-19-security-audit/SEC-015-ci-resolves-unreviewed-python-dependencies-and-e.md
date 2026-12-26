# SEC-015 — CI resolves unreviewed Python dependencies and executes them as root

**Final status (2026-12-22): fixed.** All three installs use one lock with `--require-hashes`, which rejects any other file. The audit test was removed, because it could only match workflow text. Branch: `security-11-tooling`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood low: Exploitation requires a malicious or compromised upstream release selected by pip, but installation occurs repeatedly on pull requests, master pushes, tags, and nightly runs without requiring repository access.; impact medium: Selected third-party code can control the system-test verdict and artifacts and runs as root. In GitHub CI the runner is ephemeral, already grants the runner passwordless sudo, and the workflow has only contents:read with no referenced secrets, limiting the demonstrated blast radius.) |
| Confidence | high: Every path and line was checked at 932bdfc3, and the focused offline contract test fails on all three missing controls; the only change since the audit is one more bare name (pytest-timeout) and a sibling unhashed install in browser-tests.yml. The exact package versions currently available upstream and actual developer workstation use are not necessary to establish the source defect. |
| Fingerprint | `system-tests/requirements.txt:unpinned-deps-resolved-at-runtime-executed-as-root` |
| Review chain | reproduced by Kimi k3.1-pro (v39) → final check by Kimi k3.1-pro (f147) |
| Coverage units |  |

## Where the defect is

**Root cause.** The dependency manifest and installation command do not bind packages to reviewed versions and artifact hashes, while the resulting interpreter and its pytest plugins are executed by the privileged wrapper. Exact pins without hashes would still permit artifact substitution, so both the lock data and pip's hash-enforcement mode are missing.

**Intended behaviour.** Before any privileged pytest invocation, CI should install a reviewed lock containing the complete direct and transitive dependency set with exact versions and hashes, using --require-hashes so pip rejects unlocked or substituted artifacts. Lock updates should be explicit reviewed repository changes.

### Trace
- **entrypoint** `system-tests/requirements.txt` (1) — Eight bare package declarations on lines 1-8 (pytest-timeout at line 5) allow pip to select upstream releases instead of a reviewed immutable set.
- **propagation** `.github/workflows/system-tests.yml` (54) — python -m pip install -r system-tests/requirements.txt resolves the manifest at job time without --require-hashes or a constraints file.
- **propagation** `.github/workflows/browser-tests.yml` (45) — Sibling install added by PR #141: python -m pip install -r system-tests/browser/requirements.txt resolves the same manifest (plus playwright==1.61.0) without --require-hashes; this job runs pytest as the runner user without sudo.
- **propagation** `.github/workflows/system-tests.yml` (68) — The freshly populated python interpreter is passed with -m pytest to system-tests/run-privileged.sh.
- **propagation** `system-tests/run-privileged.sh` (77) — sudo -E starts the caller-supplied command as root and preserves the caller's environment subject to sudo policy.
- **propagation** `system-tests/harness/scenario.py` (9) — The root pytest process imports third-party yaml during collection; test_scenarios.py lines 19-23 also imports pytest_asyncio, zbase32, and cryptography.
- **sink** `system-tests/run-privileged.sh` (81) — The sudo command's final "$@" is python -m pytest, so pytest and auto-loaded entry-point plugins from the unbound installation execute with root privileges.

### Evidence
- `system-tests/requirements.txt` (1) — pytest is a bare name; lines 2-8 likewise have no == pin, hash, or version bound.
- `.github/workflows/system-tests.yml` (54) — The workflow installs the unresolved manifest without --require-hashes.
- `.github/workflows/system-tests.yml` (68) — The same Python binary is handed to the privileged wrapper to run pytest.
- `.github/workflows/system-tests.yml` (12) — The reusable workflow grants only contents:read (line 12), limiting the CI credential blast radius.
- `system-tests/run-privileged.sh` (77) — Lines 77-81 execute the supplied interpreter through sudo -E after line 23 requires non-interactive sudo.
- `system-tests/harness/scenario.py` (9) — pyyaml is imported by the test harness and therefore executes in the root pytest process.
- `system-tests/tests/test_scenarios.py` (21) — zbase32 is imported here and cryptography is imported on lines 22-23.
- `system-tests/pytest.ini` (5) — addopts = -n auto --dist loadgroup requests xdist with 16 workers by default (conftest.py line 45), in addition to pytest's normal entry-point plugin loading.
- `docs/SYSTEM-TESTS.md` (78) — The privileged path is documented only for an authorized disposable host or CI runner (line 78); lines 103-118 document the wrapper and root pytest execution.
- `system-tests/tests/test_system_test_ci_contract.py` (10) — The committed fail-first contract test (lines 10-58) requires exact pins, per-artifact hashes, and a workflow install using --require-hashes; it does not inspect browser-tests.yml.
- `system-tests/browser/requirements.txt` (1) — The browser manifest (PR #141) is -r ../requirements.txt plus playwright==1.61.0: the eight shared names stay unpinned and unhashed, and the one pin carries no hash.
- `.github/workflows/browser-tests.yml` (45) — python -m pip install -r system-tests/browser/requirements.txt runs on every pull request and push without --require-hashes; line 62 then runs browser/run.sh as the runner user.

## Mechanism

system-tests/requirements.txt declares eight bare package names with neither exact versions nor hashes (pytest-timeout was added on line 5 by PR #140's fix plan), and no Python lock or constraints file binds the direct and transitive set. The system-test workflow installs this manifest at run time without --require-hashes, then passes the same interpreter to run-privileged.sh, which invokes it through sudo -E. A malicious or compromised maintainer of a selected direct or transitive distribution can therefore introduce code that pytest imports or auto-loads as root, affecting the CI verdict and uploaded artifacts. The workflow has contents:read permission and references no secrets, and GitHub-hosted runners are ephemeral with passwordless sudo, which bounds the incremental CI impact. The documentation restricts the privileged path to an authorized disposable host or CI runner. PR #141 added a sibling install: .github/workflows/browser-tests.yml installs system-tests/browser/requirements.txt (which is -r ../requirements.txt plus playwright==1.61.0 without a hash) with no --require-hashes; that job runs browser/run.sh as the runner user without sudo, so the root execution path remains run-privileged.sh. This finding establishes mutable, unreviewed code reaching the root execution path; it does not allege that any current upstream package is malicious. Re-verified at 932bdfc3: no pin, hash or --require-hashes was added and the committed test still fails on all three missing controls.

## Reproduction (fails on current master)

- Test: `system-tests/tests/test_system_test_ci_contract.py::test_sec_system_test_python_dependencies_are_immutable`
- Files: `system-tests/tests/test_system_test_ci_contract.py`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true PIP_NO_INDEX=1 PYTHONDONTWRITEBYTECODE=1 PYTEST_DISABLE_PLUGIN_AUTOLOAD=1 timeout 60s python3 -m pytest --noconftest -p no:cacheprovider -o addopts='' system-tests/tests/test_system_test_ci_contract.py -k test_sec_system_test_python_dependencies_are_immutable 2>&1 | tee $AUDIT_RUN/agents/v58/scratch/SEC-015-run.txt
```

- Native interface and input: A malicious or compromised maintainer of a direct or transitive Python dependency can publish a release that the unbounded resolver selects without needing repository write access.

- Payload / fixture: `Representative bare requirement: pytest, with no == pin or --hash, consumed by python -m pip install -r system-tests/requirements.txt. The test uses source text only and no malicious package.`

Observed result: 1 failed, 5 deselected. Failing assertion: AssertionError: requirements lack exact == pins: ['pytest', 'pytest-asyncio', 'pytest-xdist', 'pytest-rerunfailures', 'pytest-timeout', 'pyyaml', 'z-base-32', 'cryptography']; requirements lack hashes: [the same eight]; workflow does not install system-tests/requirements.txt with --require-hashes.

## Conditions

- An attacker must control or compromise a release selected for a direct or transitive dependency; the local evidence proves the missing binding, not an existing upstream compromise.
- During the CI installation step, pip must resolve the attacker's selected release from the configured package index.
- The privileged path requires non-interactive sudo. GitHub-hosted runners provide passwordless sudo; documented manual use is restricted to an authorized disposable host or CI runner.

## Suggested fix

Replace system-tests/requirements.txt with a reviewed, complete direct-and-transitive lock for the workflow's Python version, recording exact == versions and SHA-256 hashes for every artifact. In .github/workflows/system-tests.yml line 54 install that file with --require-hashes, update setup-python's cache-dependency-path if the filename changes, and make .github/workflows/browser-tests.yml line 45 and system-tests/browser/requirements.txt (playwright needs a hash too) install from the same locked input. Update docs/SYSTEM-TESTS.md installation instructions to use the same locked input. Keep the committed contract test as the regression check and extend it to the browser install line.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
