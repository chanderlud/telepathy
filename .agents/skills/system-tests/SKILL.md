---
name: system-tests
description: Run and troubleshoot Telepathy's end-to-end system tests, which drive the CLI through network namespaces against Docker Compose relay and DNS services. Use when running the suite or when a runner fails to start. To diagnose a failed test from its debug.json, use system-test-artifact-analysis.
---

# System Tests

The browser end-to-end tests in `system-tests/browser` use the same Compose services through their own runner. See `docs/BROWSER-TESTS.md`.

## Choose a runner

- `system-tests/run-in-user-namespace.sh` when `unshare --user --map-root-user true` succeeds. Never start it or `slirp4netns` as root, also not with stand-ins for other commands. That can unmount `/dev` and `/sys` for the whole machine, and the launcher refuses it.
- `system-tests/run-privileged.sh` otherwise, when `sudo -n true` succeeds. CI uses this one. Start it as the normal user. It calls `sudo` itself for host topology and pytest, then restores the host state it changed.

You may run either without asking, including the transient scope below. Report the suite unavailable only when neither can start pytest, with the commands and errors. If a requirement is missing, user namespaces are blocked or your only account is root, read [host setup](references/host-setup.md).

A lock in `~/.cache` serializes your runs because the services bind fixed host ports. If another run holds it, wait and retry. It does not cover other accounts on the machine, whose runs would stop yours.

## Run

```sh
python3 -m venv --upgrade ~/.cache/telepathy-system-tests-venv
~/.cache/telepathy-system-tests-venv/bin/python -m pip install -r system-tests/requirements.txt
bash system-tests/build.sh
SYSTEM_TEST_ARTIFACTS_DIR="$HOME/.cache/telepathy-system-tests-artifacts/run" \
  system-tests/run-in-user-namespace.sh \
  ~/.cache/telepathy-system-tests-venv/bin/python -m pytest system-tests/tests \
  --test-iterations 1 --save-artifacts failures
```

Swap in `run-privileged.sh` if you chose it. Always pass that interpreter explicitly, because the runner executes what it is given and the system Python may lack pytest. Rebuild with `build.sh` after changing Rust code.

One run with one iteration is normal validation. For risky concurrency changes, or to replay a failure, read [replays and repeated runs](references/replays.md).

In the handoff, name the runner and report passes, failures, skips and interruptions.

## Task limits

Every CLI, worker and container shares the workspace's process and thread limit. `EAGAIN`, `Errno 11`, `can't start new thread`, `failed to spawn thread` or CLI exit code 101 means a run hit a limit, not that the product failed.

An agent's own service can have a lower limit than the container. Check it with:

```sh
cat "/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/pids.max"
```

If it prints a number below 4096, run the privileged runner in a scope with its own limit. Fewer pytest workers do not avoid that limit.

```sh
sudo systemd-run --scope --quiet -p TasksMax=6144 -- \
  runuser -u "$(id -un)" -- env HOME="$HOME" PATH="$PATH" \
  SYSTEM_TEST_ARTIFACTS_DIR="$HOME/.cache/telepathy-system-tests-artifacts/run" \
  system-tests/run-privileged.sh \
  ~/.cache/telepathy-system-tests-venv/bin/python -m pytest system-tests/tests \
  --test-iterations 1 --save-artifacts failures
```

Add variables such as `SYSTEM_TEST_ORDER_SEED` or `RUST_LOG` to the `env` list. If the container itself is close to `/sys/fs/cgroup/pids.max`, lower `SYSTEM_TEST_WORKERS`. The Concurrency section of `docs/SYSTEM-TESTS.md` has measurements.

## When a run fails

Each run writes a `run-*` directory under `SYSTEM_TEST_ARTIFACTS_DIR`. Keep it until the investigation ends.

| Symptom | Look at |
| --- | --- |
| A test failed after its two automatic reruns | Its `debug.json`, with the `system-test-artifact-analysis` skill. This is evidence about the product |
| `uid_map ... Operation not permitted` | User namespaces are blocked. Use the privileged runner |
| Slirp did not start | `slirp.log`, and whether `slirp4netns` is installed |
| Compose did not start | `relay.log`, `dns.log`, the fixed ports and the lock |
| Namespace or netem setup failed | The topology snapshots and `cleanup.json`. Keep the nested namespaces and forwarding rules as they are |
| `CLI processes outlived their test` | The fixture or test that started that CLI. This is a harness bug |
| The run was interrupted | Nothing about the product. After a privileged run, clients and `ns-*` namespaces can survive. Other agents may own some, so remove only `telepathy-cli` processes under your worktree and namespaces whose `sudo ip netns pids` is empty |
