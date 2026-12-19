from __future__ import annotations

import json
import os
import re
import sys
from random import Random
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

import pytest

from harness.process import CliProcess, kill_leftover_cli_processes
from harness.topology import TopologyManager


SYSTEM_TEST_ROOT = Path(__file__).resolve().parent
REPO_ROOT = SYSTEM_TEST_ROOT.parent
BUILD_SCRIPT = SYSTEM_TEST_ROOT / "build.sh"
RUST_TARGET = REPO_ROOT / "rust" / "target" / "debug"

if str(SYSTEM_TEST_ROOT) not in sys.path:
    sys.path.insert(0, str(SYSTEM_TEST_ROOT))

BINARY_PATHS = {
    "cli": str(RUST_TARGET / "telepathy-cli"),
}
FAILED_PROFILES: dict[str, str] = {}
FAILED_ORDER_SEEDS: dict[str, str] = {}
# Per-test attempt history, gathered on the xdist controller from every report.
# A test that fails and then passes on a rerun is flaky: it does not fail the
# run, but it is written to TEST_OUTCOMES_FILE so CI can surface it.
RERUN_COUNTS: dict[str, int] = {}
RERUN_REASONS: dict[str, list[str]] = {}
FINAL_OUTCOMES: dict[str, str] = {}
TEST_OUTCOMES_FILE = "test-outcomes.json"
# Failed attempts are retried this many times before the test counts as a hard
# failure. Attempt artifacts are saved for every failed attempt, including the
# ones a rerun later recovers.
SYSTEM_TEST_RERUNS = 2
SYSTEM_TEST_ORDER_SEED_ENV = "SYSTEM_TEST_ORDER_SEED"
SYSTEM_TEST_ORDER_SEED_PROPERTY = "system_test_order_seed"
SYSTEM_TEST_WORKERS_ENV = "SYSTEM_TEST_WORKERS"
DEFAULT_SYSTEM_TEST_WORKERS = 16


def system_test_workers(environ: dict[str, str] | os._Environ[str] = os.environ) -> int:
    """The xdist worker count: SYSTEM_TEST_WORKERS, else the default.

    0 runs every test in the pytest process itself.
    """
    raw = environ.get(SYSTEM_TEST_WORKERS_ENV, "").strip()
    if not raw:
        return DEFAULT_SYSTEM_TEST_WORKERS
    try:
        workers = int(raw)
    except ValueError:
        workers = -1
    if workers < 0:
        raise pytest.UsageError(
            f"{SYSTEM_TEST_WORKERS_ENV} must be a non-negative integer, got {raw!r}"
        )
    return workers


def pytest_xdist_auto_num_workers(config: pytest.Config) -> int:
    """Answers pytest.ini's `-n auto`."""
    _ = config
    return system_test_workers()


def pytest_addoption(parser: pytest.Parser) -> None:
    parser.addoption(
        "--artifacts-dir",
        action="store",
        default=os.environ.get("SYSTEM_TEST_ARTIFACTS_DIR", str(SYSTEM_TEST_ROOT / "artifacts")),
        help="Directory for system-test failure artifacts.",
    )
    parser.addoption(
        "--save-artifacts",
        action="store",
        choices=("failures", "all", "none"),
        default="failures",
        help="Save system-test artifacts for failures, all tests, or none.",
    )
    parser.addoption(
        "--test-iterations",
        action="store",
        type=int,
        default=8,
        help="Run each collected test this many times.",
    )


def pytest_configure(config: pytest.Config) -> None:
    if not hasattr(config, "workerinput"):
        FAILED_PROFILES.clear()
        FAILED_ORDER_SEEDS.clear()

    # result = subprocess.run(
    #     ["bash", str(BUILD_SCRIPT)],
    #     cwd=str(REPO_ROOT),
    #     capture_output=True,
    #     text=True,
    #     check=False,
    # )
    # if result.returncode != 0:
    #     message = (
    #         "system-test build failed.\n"
    #         f"stdout:\n{result.stdout}\n"
    #         f"stderr:\n{result.stderr}"
    #     )
    #     raise pytest.UsageError(message)

    config._system_test_binary_paths = BINARY_PATHS
    config._system_test_artifacts_dir = Path(config.getoption("artifacts_dir")).resolve()
    config._system_test_save_artifacts = str(config.getoption("save_artifacts"))
    config._system_test_order_seed = _resolve_order_seed(config)
    config._system_test_artifacts_dir.mkdir(parents=True, exist_ok=True)
    config._system_test_artifacts_dir.chmod(0o700)


def pytest_configure_node(node: pytest.Node) -> None:
    seed = getattr(node.config, "_system_test_order_seed", None)
    if isinstance(seed, str):
        node.workerinput[SYSTEM_TEST_ORDER_SEED_PROPERTY] = seed


def pytest_collection_modifyitems(config: pytest.Config, items: list[pytest.Item]) -> None:
    seed = getattr(config, "_system_test_order_seed", None)
    _seeded_shuffle(items, seed)
    for item in items:
        item.add_marker(pytest.mark.flaky(reruns=SYSTEM_TEST_RERUNS, reruns_delay=5))


def pytest_generate_tests(metafunc: pytest.Metafunc) -> None:
    if "iteration_id" not in metafunc.fixturenames:
        return

    iterations = int(metafunc.config.getoption("test_iterations") or 1)
    if iterations < 1:
        raise pytest.UsageError("--test-iterations must be >= 1")

    ids = [f"iter-{index}" for index in range(iterations)]
    metafunc.parametrize("iteration_id", [str(index) for index in range(iterations)], ids=ids)


@pytest.hookimpl(hookwrapper=True)
def pytest_runtest_makereport(item: pytest.Item, call: pytest.CallInfo[Any]) -> Any:
    outcome = yield
    rep = outcome.get_result()
    setattr(item, f"rep_{rep.when}", rep)

    profile = getattr(item, "callspec", None)
    params = getattr(profile, "params", {})
    profile_name = getattr(params.get("profile"), "name", None)
    if isinstance(profile_name, str):
        rep.user_properties.append(("system_test_profile", profile_name))

    order_seed = getattr(item.config, "_system_test_order_seed", None)
    if isinstance(order_seed, str):
        rep.user_properties.append((SYSTEM_TEST_ORDER_SEED_PROPERTY, order_seed))


def pytest_runtest_logreport(report: pytest.TestReport) -> None:
    _record_attempt(report)
    if not report.failed:
        return

    profile = next(
        (
            value
            for key, value in report.user_properties
            if key == "system_test_profile" and isinstance(value, str)
        ),
        "none",
    )
    FAILED_PROFILES.setdefault(report.nodeid, profile)

    order_seed = next(
        (
            value
            for key, value in report.user_properties
            if key == SYSTEM_TEST_ORDER_SEED_PROPERTY and isinstance(value, str)
        ),
        None,
    )
    if isinstance(order_seed, str):
        FAILED_ORDER_SEEDS.setdefault(report.nodeid, order_seed)


def _record_attempt(report: pytest.TestReport) -> None:
    if report.outcome == "rerun":
        RERUN_COUNTS[report.nodeid] = RERUN_COUNTS.get(report.nodeid, 0) + 1
        RERUN_REASONS.setdefault(report.nodeid, []).append(_failure_headline(report))
        return
    if report.failed:
        FINAL_OUTCOMES[report.nodeid] = "failed"
        RERUN_REASONS.setdefault(report.nodeid, []).append(_failure_headline(report))
    elif report.when == "call" and report.nodeid not in FINAL_OUTCOMES:
        FINAL_OUTCOMES[report.nodeid] = "skipped" if report.skipped else "passed"
    elif report.when == "setup" and report.skipped:
        FINAL_OUTCOMES.setdefault(report.nodeid, "skipped")


def _failure_headline(report: pytest.TestReport) -> str:
    crash = getattr(report.longrepr, "reprcrash", None)
    message = getattr(crash, "message", None)
    if not isinstance(message, str):
        message = getattr(report, "longreprtext", "") or ""
    lines = [line for line in message.strip().splitlines() if line.strip()]
    headline = lines[0] if lines else "no failure message"
    return f"{report.when}: {headline[:300]}"


def build_test_outcomes(order_seed: str | None) -> dict[str, Any]:
    """Summarizes this run's attempts: flaky tests passed after a rerun."""
    tests = []
    for nodeid in sorted(set(FINAL_OUTCOMES) | set(RERUN_COUNTS)):
        outcome = FINAL_OUTCOMES.get(nodeid, "failed")
        reruns = RERUN_COUNTS.get(nodeid, 0)
        if outcome == "passed" and reruns:
            outcome = "flaky"
        reasons = RERUN_REASONS.get(nodeid, [])
        tests.append(
            {
                "nodeid": nodeid,
                "outcome": outcome,
                "failed_attempts": len(reasons),
                "failure_reasons": reasons,
            }
        )
    counts: dict[str, int] = {}
    for test in tests:
        counts[test["outcome"]] = counts.get(test["outcome"], 0) + 1
    return {"order_seed": order_seed, "counts": counts, "tests": tests}


def pytest_sessionfinish(session: pytest.Session, exitstatus: int) -> None:
    _ = exitstatus
    # Runs on every xdist worker too, including after an interrupt.
    leftovers = kill_leftover_cli_processes()
    if leftovers:
        print(f"killed CLI processes still running at session end: {leftovers}")
    if hasattr(session.config, "workerinput"):
        return

    artifacts_dir = getattr(session.config, "_system_test_artifacts_dir", None)
    if isinstance(artifacts_dir, Path):
        outcomes = build_test_outcomes(getattr(session.config, "_system_test_order_seed", None))
        (artifacts_dir / TEST_OUTCOMES_FILE).write_text(
            json.dumps(outcomes, indent=2), encoding="utf-8"
        )

    for nodeid, profile in sorted(FAILED_PROFILES.items()):
        seed = FAILED_ORDER_SEEDS.get(nodeid)
        if isinstance(seed, str):
            print(f"{nodeid} profile={profile} system_test_order_seed={seed}")
        else:
            print(f"{nodeid} profile={profile}")


def pytest_report_header(config: pytest.Config) -> list[str]:
    seed = getattr(config, "_system_test_order_seed", None)
    if isinstance(seed, str):
        return [f"system_test_order_seed={seed}"]
    return []


def _sanitize_nodeid(nodeid: str) -> str:
    safe = []
    for char in nodeid:
        if char.isalnum() or char in ("-", "_", "."):
            safe.append(char)
        else:
            safe.append("_")
    return "".join(safe)


def _serialize_topology(topology: TopologyManager) -> dict[str, Any]:
    discovery: dict[str, dict[str, str]] = {}
    for namespace in topology.client_namespaces:
        discovery[namespace] = {
            "relay_url": topology.relay_url(namespace),
            "dns_endpoint": topology.dns_endpoint(namespace),
            "dns_origin_domain": topology.dns_origin_domain(namespace),
            "pkarr_relay": topology.pkarr_relay(namespace),
        }
    return {
        "client_namespaces": list(topology.client_namespaces),
        "discovery": discovery,
    }


def _serialize_cli_pair(cli_pair: dict[str, CliProcess]) -> dict[str, Any]:
    return {
        actor_name: {
            "stdout": actor.stdout_lines(),
            "stderr": actor.stderr_lines(),
        }
        for actor_name, actor in cli_pair.items()
    }


def _serialize_cli_fixture(value: Any) -> dict[str, Any] | None:
    if isinstance(value, dict):
        return _serialize_cli_pair(value)
    actors = getattr(value, "actors", None)
    if isinstance(actors, dict):
        return _serialize_cli_pair(actors)
    return None


def _serialize_profile(profile: Any) -> Any:
    if hasattr(profile, "__dict__"):
        return dict(vars(profile))
    return repr(profile)


def _seeded_shuffle(items: list[Any], seed: str | None) -> None:
    if isinstance(seed, str) and len(items) > 1:
        Random(seed).shuffle(items)


def _build_debug_artifact_payload(
    *,
    nodeid: str,
    failed: bool,
    setup_report: Any,
    call_report: Any,
    teardown_report: Any,
    funcargs: dict[str, Any],
    order_seed: str | None,
) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "nodeid": nodeid,
        "failed": failed,
        "reports": {
            "setup": getattr(setup_report, "longreprtext", ""),
            "call": getattr(call_report, "longreprtext", ""),
            "teardown": getattr(teardown_report, "longreprtext", ""),
        },
    }

    profile = funcargs.get("profile")
    topology = funcargs.get("topology")

    if profile is not None:
        payload["profile"] = _serialize_profile(profile)
    if topology is not None:
        payload["topology"] = _serialize_topology(topology)
    for fixture_name in ("cli_pair", "room_cli_three", "room_cli_four", "room_cli_twenty"):
        serialized = _serialize_cli_fixture(funcargs.get(fixture_name))
        if serialized is not None:
            payload[fixture_name] = serialized
    if failed and isinstance(order_seed, str):
        payload[SYSTEM_TEST_ORDER_SEED_PROPERTY] = order_seed

    return payload


def _resolve_order_seed(config: pytest.Config) -> str | None:
    workerinput = getattr(config, "workerinput", None)
    if isinstance(workerinput, dict):
        seed = workerinput.get(SYSTEM_TEST_ORDER_SEED_PROPERTY)
        if isinstance(seed, str) and seed:
            return seed

    seed = os.environ.get(SYSTEM_TEST_ORDER_SEED_ENV)
    if isinstance(seed, str) and seed:
        return seed

    return None


@pytest.fixture(autouse=True)
def no_cli_outlives_its_test() -> Any:
    """Kills any CLI still running once the test's fixtures are torn down.

    Autouse fixtures set up before the fixtures a test requests, so this
    teardown runs after theirs. A CLI found here is a harness bug: the fixture
    or test that started it did not stop it, so the test errors in teardown.
    """
    yield
    leftovers = kill_leftover_cli_processes()
    if leftovers:
        pytest.fail(
            f"CLI processes outlived their test and were killed: pids {leftovers}",
            pytrace=False,
        )


@pytest.fixture(autouse=True)
def record_test_artifacts(request: pytest.FixtureRequest) -> Any:
    yield

    config = request.config
    save_mode = getattr(config, "_system_test_save_artifacts", "failures")
    if save_mode == "none":
        return

    setup_report = getattr(request.node, "rep_setup", None)
    call_report = getattr(request.node, "rep_call", None)
    teardown_report = getattr(request.node, "rep_teardown", None)

    failed = any(
        report is not None and report.failed
        for report in (setup_report, call_report, teardown_report)
    )
    if save_mode == "failures" and not failed:
        return

    artifacts_root = getattr(config, "_system_test_artifacts_dir", SYSTEM_TEST_ROOT / "artifacts")
    timestamp = datetime.now(UTC).strftime("%Y%m%dT%H%M%SZ")
    test_dir = artifacts_root / f"{_sanitize_nodeid(request.node.nodeid)}__{timestamp}"
    test_dir.mkdir(parents=True, exist_ok=True)

    funcargs = getattr(request.node, "funcargs", {})
    payload = _build_debug_artifact_payload(
        nodeid=request.node.nodeid,
        failed=failed,
        setup_report=setup_report,
        call_report=call_report,
        teardown_report=teardown_report,
        funcargs=funcargs,
        order_seed=getattr(config, "_system_test_order_seed", None),
    )

    payload_path = test_dir / "debug.json"
    payload_path.write_text(json.dumps(payload, indent=2), encoding="utf-8")


@pytest.fixture
def worker_tag() -> str:
    worker = os.environ.get("PYTEST_XDIST_WORKER", "0")
    if worker in {"", "master"}:
        return "0"

    match = re.search(r"(\d+)$", worker)
    if not match:
        return "0"
    return match.group(1)


@pytest.fixture
def iteration_id(request: pytest.FixtureRequest) -> str:
    param = getattr(request, "param", "0")
    return str(param)


@pytest.fixture(autouse=True)
def _attach_iteration_id(iteration_id: str) -> None:
    _ = iteration_id


@pytest.fixture(scope="session")
def binaries(pytestconfig: pytest.Config) -> dict[str, str]:
    return pytestconfig._system_test_binary_paths
