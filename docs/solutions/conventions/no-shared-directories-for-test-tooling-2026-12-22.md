---
title: Keep Development Locks and Tools Out of Shared Directories
date: 2026-12-22
category: docs/solutions/conventions/
module: system-test launchers and debug scripts
problem_type: convention
component: testing_framework
severity: low
applies_when:
  - "Adding a lock, cache, socket directory or fallback binary path to a script"
tags: [system-tests, locks, tmp, keyring]
---

# Keep Development Locks and Tools Out of Shared Directories

Findings: [SEC-034](../../findings/2026-12-19-security-audit/SEC-034-foreign-owned-entries-at-the-shared-system-test-.md),
[SEC-044](../../findings/2026-12-19-security-audit/SEC-044-browser-test-runner-accepts-an-unowned-lock-entr.md),
[SEC-052](../../findings/2026-12-19-security-audit/SEC-052-run-linux-debug-sh-runs-a-keyring-daemon-from-th.md).

## Problem

A fixed name in `/tmp` can be created first by another account. That blocked the test
launchers and would have let the account supply the keyring daemon `run-linux-debug.sh` ran.
`${XDG_RUNTIME_DIR:-/tmp}` has the same problem whenever the variable is unset, and gives one
user two different locks when only some shells set it.

## Solution

Every launcher uses one path under `$HOME/.cache`. `run-linux-debug.sh` takes the keyring daemon
from `PATH` only. The documented test environments and artifact directories are under `$HOME/.cache` too,
because the privileged runner starts whatever interpreter it is given.

## Pitfalls

- Tests that skip as root never ran in CI, because the suite runs through sudo. CI now also
  runs the launcher tests as a normal user.
- A lock per user does not serialize two accounts, which still share the Compose project and
  ports.
- Launcher tests must set a temporary `HOME`. The outer run holds the real lock.
