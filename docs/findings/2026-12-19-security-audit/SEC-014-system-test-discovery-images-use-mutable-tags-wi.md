# SEC-014 — System-test discovery images use mutable tags without digest pinning

**Final status (2026-12-22): fixed.** Both images are pinned by digest. The audit test was removed, because it could only match the Compose file. Branch: `security-11-tooling`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood low: Exploitation requires control of the third-party namespace or registry and a subsequent image pull by a system-test consumer.; impact medium: The selected bytes gain arbitrary container execution with host-network access and can falsify discovery behavior and test verdicts on CI or developer runs. Container containment and the absence of a demonstrated release or secret path limit the impact.) |
| Confidence | high: Every source handoff was re-read at 932bdfc3, docker-compose.yml is byte-identical to the audited version (last changed in 4c543a93), and the committed contract test fails on both tag-only references. The current registry digest is not decisive because the defect is the absence of an immutable binding against future tag changes. |
| Fingerprint | `system-tests/docker-compose.yml:discovery-images-tag-pinned-without-digest` |
| Review chain | reproduced by Kimi k3.1-pro (v36) → final check by Kimi k3.1-pro (f147) |
| Coverage units |  |

## Where the defect is

**Root cause.** The reviewed Compose file carries mutable tag names rather than immutable image digests, and the shared docker compose up invocation adds no independent identity check, so artifact identity is not preserved from source review to image execution.

**Intended behaviour.** Every externally maintained discovery image executed by the trusted test wrappers must be bound to a reviewed immutable digest, so registry-side tag changes cannot change the executed bytes without a repository change.

### Trace
- **entrypoint** `system-tests/docker-compose.yml` (3) — The relay's external registry content is selected by n0computer/iroh-relay:v1.0.2 without an @sha256 digest.
- **propagation** `system-tests/docker-compose.yml` (11) — The DNS image is likewise selected by n0computer/iroh-dns-server:v1.0.2 without a digest.
- **propagation** `system-tests/up.sh` (13) — The shared launcher starts both tag-selected services with docker compose up -d --wait and no separate artifact-identity verification.
- **propagation** `system-tests/run-privileged.sh` (59) — The privileged CI wrapper invokes the shared launcher as the calling user before running the tests.
- **propagation** `.github/workflows/system-tests.yml` (68) — The reusable CI workflow invokes run-privileged.sh for every matrix sweep.
- **propagation** `.github/workflows/ci.yml` (312) — The pull-request and push CI workflow invokes the reusable system-test workflow at line 314; line 316 selects three sweeps.
- **propagation** `system-tests/run-in-user-namespace.sh` (67) — The developer and agent wrapper invokes the same shared launcher and consumes the same tag-only references.
- **propagation** `system-tests/browser/run.sh` (45) — The browser end-to-end runner (PR #141) invokes the same shared launcher up.sh, so it consumes the same tag-only references on the host network.
- **sink** `system-tests/docker-compose.yml` (4) — The resolved relay container shares the host network namespace; the DNS container has the same sink at line 12, allowing the selected image to affect host-network discovery traffic and test outcomes.

### Evidence
- `system-tests/docker-compose.yml` (3) — The relay reference has a version tag but no immutable digest.
- `system-tests/docker-compose.yml` (11) — The DNS reference has a version tag but no immutable digest.
- `system-tests/docker-compose.yml` (4) — The relay container uses network_mode: host.
- `system-tests/docker-compose.yml` (12) — The DNS container also uses network_mode: host.
- `system-tests/up.sh` (13) — Both wrappers reach this Compose up command; it performs no digest or signature verification beyond the image references.
- `system-tests/run-privileged.sh` (59) — The privileged runner calls up.sh before host topology setup and pytest.
- `system-tests/run-in-user-namespace.sh` (67) — The local namespace runner calls the same up.sh.
- `.github/workflows/system-tests.yml` (21) — System-test sweeps run on GitHub-hosted ubuntu-latest runners.
- `.github/workflows/system-tests.yml` (68) — The CI test step invokes run-privileged.sh.
- `.github/workflows/system-tests.yml` (12) — The reusable workflow grants only contents:read (line 12), limiting the CI credential blast radius.
- `.github/workflows/ci.yml` (312) — CI invokes the reusable system-test workflow at line 314; line 316 selects three sweeps.
- `.github/workflows/system-tests-nightly.yml` (14) — The nightly workflow invokes the same reusable workflow; line 16 selects ten sweeps.
- `system-tests/tests/test_system_test_ci_contract.py` (96) — The pre-existing contract test asserts the literal relay tag, and line 97 asserts the DNS tag; these substring checks do not require a digest.
- `system-tests/tests/test_system_test_ci_contract.py` (129) — The committed fail-first assertion (test_given_compose_images_when_read_then_each_is_bound_to_a_digest, lines 114-129) requires every discovered image reference to carry a full SHA-256 digest.
- `docs/SYSTEM-TESTS.md` (3) — The documentation describes the discovery services as pinned and host-networked, establishing the intended pinning boundary.
- `rust/Cargo.lock` (2101) — The comparable Rust iroh dependency (package entry at lines 2098-2101) is bound by a lockfile checksum, while the Compose images have no equivalent immutable binding.
- `system-tests/browser/run.sh` (45) — The browser test runner (added by 938bc02c) starts the same Compose file through the shared launcher; no digest check is added on this path.
- `.github/workflows/browser-tests.yml` (62) — CI invokes system-tests/browser/run.sh on GitHub-hosted ubuntu-24.04 runners (line 17), a third consumer of the tag-selected images.

## Mechanism

The relay and DNS images consumed by the system-test Compose file are selected by registry tags without immutable digests. A writer who can re-push either n0computer tag, or a compromised registry, can therefore change the bytes selected without a Telepathy source change. When a CI runner or developer pulls and starts the suite, those bytes execute as containers in the host network namespace and can control discovery behavior and the system-test verdict. Default container isolation, read-only configuration mounts, contents:read workflow permission, and the absence of an observed release-consumer path bound the demonstrated effect: no host-filesystem escape, secret disclosure, or release compromise is claimed. The P2P transport trust baseline does not cover this separate CI and developer supply-chain boundary. Re-verified at 932bdfc3 with master e6b42c33 merged: system-tests/docker-compose.yml is unchanged since 4c543a93, both references are still tag-only, and a third consumer now pulls the same bytes: system-tests/browser/run.sh (added by 938bc02c, PR #141) starts the same Compose file through up.sh from .github/workflows/browser-tests.yml on GitHub-hosted ubuntu-24.04 runners. The committed contract test still fails on both references.

## Reproduction (fails on current master)

- Test: `system-tests/tests/test_system_test_ci_contract.py::test_given_compose_images_when_read_then_each_is_bound_to_a_digest[iter-0]`
- Files: `system-tests/tests/test_system_test_ci_contract.py`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
bash -o pipefail -c 'CARGO_NET_OFFLINE=true PIP_NO_INDEX=1 PYTHONDONTWRITEBYTECODE=1 SYSTEM_TEST_ARTIFACTS_DIR=$AUDIT_RUN/agents/v58/scratch/test-artifacts timeout 120s /usr/bin/python3 -m pytest system-tests/tests/test_system_test_ci_contract.py -q -p no:cacheprovider --test-iterations 1 2>&1 | tee $AUDIT_RUN/agents/v58/scratch/SEC-014-run.txt'
```

- Native interface and input: A registry-namespace writer or compromised registry changes what one of the two existing tags selects before a trusted CI or developer system-test pull.

- Payload / fixture: `n0computer/iroh-relay:v1.0.2`; `n0computer/iroh-dns-server:v1.0.2`

Observed result: AssertionError: discovery images must be pinned by digest: ['n0computer/iroh-relay:v1.0.2', 'n0computer/iroh-dns-server:v1.0.2']; the bounded run reported 2 failed, 4 passed in 0.84s (the second failure is the SEC-015 test in the same file; the file grew from five to six tests). The recorded run at 28d4f600 reported 1 failed, 4 passed.

## Conditions

- The attacker must control a writer for the n0computer registry namespace or the registry itself; no Telepathy user account or peer admission is involved.
- A selected tag must be re-pushed or maliciously resolved before a consumer pulls it.
- A CI runner or developer must invoke a wrapper with Docker Compose access and without an already cached image that satisfies its local resolution; a fresh CI runner or first local pull meets this condition.
- The malicious image's demonstrated network reach is the host network namespace because both services use network_mode: host.
- The demonstrated authority is container execution and influence over system-test discovery and verdicts; host escape, job-secret access, and release publication are not prerequisites or demonstrated results.

## Suggested fix

On a trusted network-enabled host, resolve and review the intended relay and DNS image versions, then pin each Compose reference as name:tag@sha256:<reviewed-digest>. Keep the committed contract test so both references must retain a 64-hex-character SHA-256 digest, and update the existing tag assertions only if their version tags change.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
