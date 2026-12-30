# Hybrid Compose System Tests

Telepathy system tests use Docker Compose to run pinned Iroh relay and PKARR
services with host networking. Peers publish and look up addresses through
the PKARR API of `iroh-dns-server`. The harness offers two execution paths.

- Local agents use `system-tests/run-in-user-namespace.sh`. This path needs no
  `sudo`; it creates an unprivileged outer user/network/mount namespace and uses
  `slirp4netns` to reach host Compose services at `192.168.254.2`.
- GitHub Actions invokes `system-tests/run-privileged.sh` as the runner user. The
  wrapper uses non-interactive `sudo` only for host topology and pytest because
  hosted runners may not permit unprivileged user namespace setup.

Both paths preserve nested client namespaces, veth pairs, forwarding rules,
reachability probes, and `tc netem`. Both generate per-run relay certificates
outside the checkout, capture Compose logs, and tear Compose down.

`tests/sessions/test_peer_lookup.py` records every packet of a client while it looks up a contact. It
fails if the client asks a DNS server, or if a packet to anything but the relay and the
PKARR server contains a Peer ID.

## Where the Tests Are

| Folder in `system-tests/` | Contents |
| --- | --- |
| `tests/calls`, `tests/rooms`, `tests/sessions` | Tests of the product with real CLIs, by subject |
| `tests/harness`, `tests/launchers`, `tests/pytest_hooks` | Tests of the harness, of the scripts that start the suite, and of `conftest.py` |
| `tests/conftest.py` | The fixtures: the network, a pair of CLIs and rooms of three, four and twenty |
| `scenarios` | The YAML scenarios that some of these tests run |
| `harness` | The network, the CLI process, the scenario runner and the namespace runner |
| `harness/clients` | What a test does with running CLIs: identities, sessions, calls, rooms and parked callbacks |

Browser end-to-end tests share this Compose stack; see
[BROWSER-TESTS.md](BROWSER-TESTS.md).

## Requirements

Common:

- Python 3.12 and `system-tests/requirements.txt`
- Rust toolchain for `system-tests/build.sh`
- Docker Engine with Compose v2 access
- `iproute2`, `iptables`, `iputils-ping`, `util-linux`, and `tc`

Local namespace mode additionally requires native Linux or WSL with unprivileged
user namespaces enabled, plus `slirp4netns`:

```sh
sudo apt-get update
sudo apt-get install slirp4netns
```

Docker socket access remains host-root-equivalent even though this path does not call
`sudo`.

The privileged CI mode additionally requires non-interactive `sudo`; the workflow invokes
the wrapper as the normal runner user so Compose and certificate generation remain
caller-owned.

## Enable Unprivileged Namespaces

Only a host administrator should change these settings. On native Ubuntu or WSL,
persist basic user-namespace support:

```sh
sudo install -d -m 0755 /etc/sysctl.d
sudo tee /etc/sysctl.d/99-telepathy-userns.conf >/dev/null <<'EOF'
kernel.unprivileged_userns_clone=1
user.max_user_namespaces=15000
EOF
sudo sysctl --system
```

Ubuntu also restricts unprivileged user namespaces through AppArmor. IQON Coder
workspaces allow them for `unshare` with an AppArmor profile. The
[host setup](../.agents/skills/system-tests/references/host-setup.md) of the
system-tests skill has the profile for other Ubuntu 24.04 hosts and for older
workspaces.

Validate the host after installing `slirp4netns`:

```sh
sysctl kernel.unprivileged_userns_clone user.max_user_namespaces \
  kernel.apparmor_restrict_unprivileged_userns
system-tests/run-in-user-namespace.sh
```

Successful validation prints `namespace preflight passed`. Do not start this runner or
`slirp4netns` as root to get around host policy. As root, the sandbox of `slirp4netns`
can unmount `/dev` and `/sys` paths for the whole host.

## Local Agent Run

From repository root:

```sh
python -m pip install -r system-tests/requirements.txt
bash system-tests/build.sh
SYSTEM_TEST_ARTIFACTS_DIR=system-tests/artifacts \
  system-tests/run-in-user-namespace.sh python -m pytest \
  system-tests/tests --save-artifacts failures
```

The launcher starts Compose, creates a blocked outer namespace, and waits for the
child to report that `unshare --user --map-root-user --net --mount` has completed.
It then attaches `slirp4netns` with CIDR `192.168.254.0/24`, waits for Slirp's ready
file descriptor, and releases pytest. This handshake avoids racing UID-map setup.
Clients reach the relay on `192.168.254.2:3340` and the PKARR server at
`http://192.168.254.2:8080/pkarr`. Nested `100.80.0.0/12` client traffic is
masqueraded through the Slirp TAP interface.

A SIGINT or SIGTERM for the launcher stops pytest first, as it does for the privileged
wrapper below. The namespaces end with their last process, so a killed pytest leaves none
behind.

A lock in `~/.cache/telepathy-system-tests.lock` serializes one account's runs,
because Compose services bind fixed host ports. A second invocation fails clearly
instead of stopping an active run. The lock does not cover other accounts, and all
of them share one Compose project, so do not run the tests from two accounts on one
machine at the same time. One run could stop the other's services.

## Privileged CI Run

Only the GitHub Actions workflow uses this path:

```sh
SYSTEM_TEST_ARTIFACTS_DIR=system-tests/artifacts \
  system-tests/run-privileged.sh \
  "$(command -v python)" -m pytest system-tests/tests --save-artifacts failures
```

This path does not create the outer user namespace or Slirp interface. Pytest runs
on the host as root. `TopologyManager` gives all clients the same private host
alias `192.168.253.1` for the relay and PKARR server. The wrapper enables
forwarding for the run, restores the prior sysctl value, removes the test loopback
alias, restores artifact ownership to the sudo caller, captures logs, and stops
Compose.

A SIGINT or SIGTERM for the wrapper stops pytest first. Pytest and the processes it
started get 30 seconds to stop the CLIs and remove their network. What still runs then is
killed, also a process whose parent has ended. A killed pytest can leave `ns-*`
namespaces and their forwarding rules behind. The next run removes those it needs.

`tests/harness/test_network.py` creates network namespaces of its own, so it needs root and is skipped
without it. Under the user-namespace launcher it runs as the root of that namespace.
`tests/launchers/test_user_namespace.py` starts the user-namespace launcher itself, always as the user.
Under the privileged wrapper pytest is root and hands the launcher to the user with
`setpriv`. Without root the test runs on a host that lets its users make namespaces.

Client veth subnets come from `100.80.0.0/12` (`CLIENT_NETWORK` in
`system-tests/harness/topology.py`), outside the `10.0.0.0/8` ranges that cloud
runners use for their own networks. Before probing forwarding, setup checks that
each client address routes to its own veth and fails with the conflicting host
route if anything else captures it.

## Per-Test Timeout

`pytest-timeout` gives each test attempt 240 seconds for setup, the test body,
and teardown. The signal method reports the timeout from the pytest worker
so the runner can continue with teardown and collect failure artifacts. This
bound leaves room for slow room-mesh waits and still bounds a stuck fixture
or command. Two automatic reruns allow up to three attempts per iteration
(12 minutes in timeouts, plus rerun delays). Each `--test-iterations` repeat
gets its own attempts. Use `--test-iterations 1` for targeted validation.

## Concurrency

`pytest.ini` passes `-n auto`, and `system-tests/conftest.py` answers it with
`SYSTEM_TEST_WORKERS`: the xdist worker count, `16` when unset (the CI setting).
`SYSTEM_TEST_WORKERS=0` runs every test in the pytest process. An explicit `-n` on
the command line still wins. `run-privileged.sh` forwards `SYSTEM_TEST_WORKERS`
and `TELEPATHY_CLI_WORKER_THREADS` (the CLI's runtime size, see
[CLI.md](CLI.md)) through `sudo`; the local namespace runner inherits them.

Each CLI runs a two-worker tokio runtime: about 4 threads when idle and under 30
in a call or a room. Coder workspaces cap the container at 8192 processes and
threads (`/sys/fs/cgroup/pids.max`), and the default fits well inside it.
Container-wide `pids.current` peaks measured during full runs, on a workspace
idling near 800 tasks:

| Run | Result | Peak `pids.current` |
| --- | --- | --- |
| 16 workers, 1 iteration | 124 passed, 1 skipped in 85 s | 1761 |
| 6 workers, 1 iteration | 124 passed, 1 skipped in 108 s | 1576 |
| 16 workers, 8 iterations (CI default) | 992 passed, 8 skipped in 263 s | 1827 |

Before the CLI runtime was sized, one CLI held 23 threads idle and up to 46 in a
call, and full runs at 6 workers exhausted the cap.

Lower `SYSTEM_TEST_WORKERS` when other heavy builds or test runs share the
workspace. A setup failure with `EAGAIN`, `can't start new thread` or a CLI
exit code 101 means the container ran out of tasks: check `pids.current` and
rerun at lower concurrency before treating it as a product failure.

The harness stops every CLI it starts. Fixtures stop the CLIs they started even
when setup fails part way, an autouse fixture kills any CLI still running after
a test's fixtures are torn down and fails that test's teardown with `CLI
processes outlived their test` (a harness bug), each worker kills leftovers at
session end, and CLIs start under `setpriv --pdeathsig KILL` so they die with
the pytest worker that started them.

## Artifacts

Each entrypoint creates a mode `0700` `run-*` directory under
`SYSTEM_TEST_ARTIFACTS_DIR`. Important files include:

- `runner.log` for runner or pytest status
- `relay.log` and `dns.log` from Compose
- `slirp.log` in local namespace mode
- `manifest.json` with seed, pytest status, and discovery endpoints in local
  namespace mode
- namespace, link, address, route, forwarding, and qdisc snapshots
- per-test `debug.json`, `setup-error.txt`, `dns-server.log`, and `cleanup.json`

Failed local preflight retains the run directory and prints its path. Do not delete
artifacts until investigation ends.

## Current Validation

On this branch, the real local unprivileged path completed:

- smoke: `4 passed in 3.69s`
- full suite, one iteration with 8 workers: `316 passed, 51 skipped in 98.25s`

The skips are the tests of the two launchers, which refuse to start as root. The suite
itself runs as mapped root inside the local user namespace. Run `tests/launchers` without
the launcher to include them.
Compose teardown was verified after the run. GitHub Actions then validated the
privileged entrypoint: all three PR sweeps passed, and full CI and Smoke reached
success.

## Troubleshooting

- `uid_map ... Operation not permitted`: the host blocks unprivileged user
  namespaces or AppArmor policy. See Enable Unprivileged Namespaces.
- `slirp4netns` missing or not ready: install it and inspect `slirp.log` in the
  printed run directory. Do not replace it with host networking in local mode.
- Compose startup failure: inspect `relay.log` and `dns.log`; check fixed ports
  `3340`, `3478`, `5300`, and `8080` and whether another run holds the lock.
  `iroh-dns-server` needs its DNS port even though no test uses it.
- Namespace forwarding failure: inspect live topology snapshots before cleanup;
  preserve `cleanup.json` semantics.
