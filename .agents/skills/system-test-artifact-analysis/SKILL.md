---
name: system-test-artifact-analysis
description: Diagnose Telepathy system-test failures from their debug.json artifacts and per-actor event timelines. Use when a system_tests CI job fails or a local run leaves failure artifacts. To run the suite, use system-tests.
---

# System Test Artifact Analysis

Reconstruct what each actor did, then decide whether the failure is a product bug, an environment problem or a scenario bug before changing anything.

## Get the artifacts

```sh
gh run list --branch <branch> --limit 5
gh run view <run-id> --json jobs --jq '.jobs[] | select(.conclusion=="failure") | {name, databaseId}'
gh run download <run-id> --dir ~/.cache/telepathy-ci-artifacts -p "system-tests-artifacts-*"
```

There is one directory per failed attempt, named `tests_<folder>_<file>.py__<test>_<iter>-<profile>___<timestamp>`, for example `tests_rooms_test_membership.py__...`. Sweeps differ only by seed, `<run-id>-<sweep-index>`. The same test failing in several sweeps is close to deterministic under CI timing. A failure that follows one sweep across runs depends on test order.

## Read debug.json

| Key | Contents |
| --- | --- |
| `cli_pair`, `room_cli_three` and similar | Each actor's full `stdout` (JSON events and acks) and `stderr` (tracing log). Start here |
| `reports.setup`, `reports.call`, `reports.teardown` | The pytest failure. For tests written in Python it is a bare traceback without transcripts |
| `nodeid`, `profile`, `topology`, `system_test_order_seed` | Test ID, network profile, endpoints and seed |

Print a timeline per actor:

```python
import glob, json, os, re

path = glob.glob(os.path.expanduser('~/.cache/telepathy-ci-artifacts/*/*/debug.json'))[0]
actors = json.load(open(path))['cli_pair']
noise = {'session_waiting_for_event', 'connection_path', 'session_keep_alive_sent',
         'session_continuing_after_call'}
for actor, data in actors.items():
    print('---', actor)
    for line in data['stderr']:
        line = re.sub(r'\x1b\[[0-9;]*m', '', line)
        match = re.search(r'(\d{2}:\d{2}:\d{2}\.\d+).*event="([a-z_]+)"', line)
        if match and match[2] not in noise:
            print(' ', match[1], match[2])
```

[events.md](references/events.md) groups the event names by area. Match the two actors' views of a connection by `session.id`, `old_session.id` and peer key. A `session.open` span is the dialing side and a bare `session.init` is the listening side.

## Classify

- Compare with passing runs of the same test and with `master` (`gh run list --branch master --workflow system-tests-nightly.yml`) to separate existing flakes from regressions.
- A setup failure such as `manager_active Active event not observed` or `pkarr records not published` is infrastructure. `conftest.py` reruns each test up to `SYSTEM_TEST_RERUNS` times and reports a later pass as flaky.
- In-process integration tests use direct connections, so they can't reproduce slow detection of a dead network. Reproduce races there with lock barriers or probe gates, never sleeps.

## Easily misread

- **Repeated `Connected` events are normal.** `connection_monitor` re-emits the status every second. Real churn shows repeated `session_collision_*`, `session_cleaned_up` or `Inactive`.
- **A dead session can still look connected.** If `Connected` keeps arriving while the session task logs nothing, the task is stuck or gone and only its map entry survives.
- **Relayed connections die slowly.** A dead peer has looked alive for about 39 seconds. Collision decisions in that window treat it as live, so `kept_existing` can kill fresh dials.
- **Call deadlines.** The callee's offer expires 10 seconds after it first received the `Hello` (`HELLO_TIMEOUT`). It then sends `Reject` (`Unanswered`), and the caller ends with "did not respond". The caller's own deadline is 12 seconds, or 22 with a ringtone, and fires only if that `Reject` never arrived. Redials, prompt transfers and parked prompts keep the original deadlines. Room-goodbye and replacement graces are 500 ms. With no terminal event after 12 seconds, the negotiation never reached its read loop, so look earlier.
- **Name prefixes.** Searching for `incoming_connection` also matches `incoming_connection_failed`.
- **Scenario order.** After `restart_actor`, a scenario needs `start_manager` and a wait for `manager_active Active`. `accept_call` uses the `request_id` of the last prompt, so "unknown accept_call request_id" means that prompt was canceled first.

## Related files

- `system-tests/harness/scenario.py` defines the scenario steps and the `${actor.field}` captures.
- `system-tests/harness/process.py` reads the CLI's event stream.
- `docs/solutions/runtime-errors/` records earlier collision and race fixes.
