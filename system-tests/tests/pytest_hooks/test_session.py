"""Runs a pytest session of its own with the real conftest.py, because its hooks and
fixtures decide whether a failure is reported and what is kept of it."""

from __future__ import annotations

import json
import os
import re
import stat
import subprocess
import sys
from pathlib import Path

import pytest

SYSTEM_TEST_ROOT = Path(__file__).resolve().parents[2]

FAKE_CLI = """#!/usr/bin/env bash
printf 'opening the microphone\\n' >&2
printf '{"kind":"event","type":"ready","version":"zoë"}\\n'
exec sleep 300
"""

SESSION_TESTS = """
import asyncio
import os
from pathlib import Path

import pytest

from harness.process import CliProcess
from harness.topology import NetworkProfile

HERE = Path(__file__).parent
BAD_MOBILE = NetworkProfile("bad_mobile", 250, 100, 3.0, True, 102)


def attempts(name):
    log = HERE / name
    with log.open("a") as handle:
        handle.write("x")
    return log.stat().st_size


@pytest.fixture
async def cli_pair():
    cli = CliProcess(str(HERE / "cli"), None, 0, ["127.0.0.1"])
    await cli.start()
    await cli.expect_event(lambda event: event["type"] == "ready", 10)
    yield {"alice": cli}
    await cli.terminate()


def test_passes():
    pass


def test_skips():
    pytest.skip("needs a microphone")


@pytest.mark.parametrize("profile", [BAD_MOBILE], ids=lambda profile: profile.name)
async def test_fails(cli_pair, profile):
    raise AssertionError("bob never heard alice")


def test_passes_on_the_second_attempt():
    assert attempts("flaky-attempts") > 1, "too early"


async def test_leaves_a_cli_running():
    cli = CliProcess(str(HERE / "cli"), None, 0, ["127.0.0.1"])
    await cli.start()
    with (HERE / "left-running").open("a") as handle:
        handle.write(f"{cli.pid}\\n")


@pytest.fixture
def broken_setup():
    raise OSError("no namespace")


def test_setup_fails(broken_setup):
    pass
"""


# A plugin named with -p would give way to xdist's own worker count.
LOAD_CONFTEST = f"""
import importlib.util

spec = importlib.util.spec_from_file_location("system_conftest", {str(SYSTEM_TEST_ROOT / "conftest.py")!r})
system_conftest = importlib.util.module_from_spec(spec)
spec.loader.exec_module(system_conftest)
globals().update(
    {{name: value for name, value in vars(system_conftest).items() if not name.startswith("__")}}
)
"""


def _run_session(
    folder: Path, *arguments: str, workers: int = 0, seed: str | None = None
) -> subprocess.CompletedProcess[str]:
    (folder / "conftest.py").write_text(LOAD_CONFTEST, encoding="utf-8")
    environment = {
        name: value
        for name, value in os.environ.items()
        if not name.startswith(("PYTEST_", "SYSTEM_TEST_"))
    } | {
        "PYTHONPATH": str(SYSTEM_TEST_ROOT),
        "SYSTEM_TEST_WORKERS": str(workers),
        "SYSTEM_TEST_ARTIFACTS_DIR": str(folder / "artifacts"),
    }
    if seed is not None:
        environment["SYSTEM_TEST_ORDER_SEED"] = seed
    return subprocess.run(
        [
            sys.executable, "-m", "pytest", "-p", "no:cacheprovider",
            "-c", str(SYSTEM_TEST_ROOT / "pytest.ini"), "--rootdir", str(folder),
            *arguments, str(folder),
        ],
        cwd=folder,
        env=environment,
        capture_output=True,
        text=True,
        timeout=180,
    )  # fmt: skip


def _debug_files(folder: Path) -> dict[str, list[dict]]:
    found: dict[str, list[dict]] = {}
    for path in sorted((folder / "artifacts").glob("*/debug.json")):
        payload = json.loads(path.read_text(encoding="utf-8"))
        found.setdefault(payload["nodeid"].split("::")[1], []).append(payload)
    return found


def _is_running(pid: int) -> bool:
    try:
        state = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0]
    except (FileNotFoundError, ProcessLookupError):
        return False
    return state not in {"Z", "X"}


def test_session_reports_every_failure_and_keeps_its_evidence(tmp_path: Path) -> None:
    (tmp_path / "test_session.py").write_text(SESSION_TESTS, encoding="utf-8")
    cli = tmp_path / "cli"
    cli.write_text(FAKE_CLI, encoding="utf-8")
    cli.chmod(0o755)

    result = _run_session(tmp_path, "--test-iterations", "1", workers=4, seed="seed-ø")

    output = result.stdout + result.stderr
    assert result.returncode == 1, output
    summary = json.loads((tmp_path / "artifacts" / "test-outcomes.json").read_text())
    assert summary["order_seed"] == "seed-ø"
    outcomes = {
        re.split(r"::|\[", test["nodeid"])[1]: (test["outcome"], test["failed_attempts"])
        for test in summary["tests"]
    }
    # A test that failed gets two more attempts.
    assert outcomes == {
        "test_passes": ("passed", 0),
        "test_skips": ("skipped", 0),
        "test_fails": ("failed", 3),
        "test_passes_on_the_second_attempt": ("flaky", 1),
        "test_leaves_a_cli_running": ("failed", 3),
        "test_setup_fails": ("failed", 3),
    }, output

    left_running = [int(pid) for pid in (tmp_path / "left-running").read_text().split()]
    assert len(left_running) == 3
    assert not any(map(_is_running, left_running)), "a leaked CLI outlived the session"
    leak = next(test for test in summary["tests"] if "leaves_a_cli" in test["nodeid"])
    assert "outlived their test and were killed" in leak["failure_reasons"][0]
    assert str(left_running[0]) in leak["failure_reasons"][0]

    assert "system_test_order_seed=seed-ø" in result.stdout
    assert re.search(
        r"test_fails\[\S+\] profile=bad_mobile system_test_order_seed=seed-ø", result.stdout
    ), output
    assert re.search(r"test_setup_fails\[\S+\] profile=none system_test", result.stdout), output
    assert not re.search(r"(test_passes|test_skips)\[\S+\] profile=", result.stdout), output

    artifacts = tmp_path / "artifacts"
    assert stat.S_IMODE(artifacts.stat().st_mode) == 0o700
    debug = _debug_files(tmp_path)
    kept = {name.split("[")[0]: files for name, files in debug.items()}
    assert {name: len(files) for name, files in kept.items()} == {
        "test_fails": 3,
        "test_passes_on_the_second_attempt": 1,
        "test_leaves_a_cli_running": 3,
        "test_setup_fails": 3,
    }
    failure = kept["test_fails"][0]
    assert failure["failed"] is True
    assert "bob never heard alice" in failure["reports"]["call"]
    assert failure["reports"]["teardown"] == ""
    assert failure["profile"]["name"] == "bad_mobile"
    assert failure["system_test_order_seed"] == "seed-ø"
    assert failure["cli_pair"]["alice"] == {
        "stdout": [{"kind": "event", "type": "ready", "version": "zoë"}],
        "stderr": ["opening the microphone"],
    }
    assert "no namespace" in kept["test_setup_fails"][0]["reports"]["setup"]


TEARDOWN_TESTS = """
from pathlib import Path
from types import SimpleNamespace

import pytest

from harness.process import CliProcess

HERE = Path(__file__).parent


@pytest.fixture
async def room_cli_three():
    cli = CliProcess(str(HERE / "cli"), None, 0, ["127.0.0.1"])
    await cli.start()
    await cli.expect_event(lambda event: event["type"] == "ready", 10)
    yield SimpleNamespace(actors={"carol": cli})
    await cli.terminate()
    raise RuntimeError("a forwarding rule is left")


async def test_room_whose_teardown_fails(room_cli_three):
    pass


async def test_leaves_a_cli_running():
    await CliProcess(str(HERE / "cli"), None, 0, ["127.0.0.1"]).start()
"""


def test_failure_in_teardown_keeps_its_evidence(tmp_path: Path) -> None:
    """Both tests pass their call. A fixture cannot see what fails after it."""
    (tmp_path / "test_teardown.py").write_text(TEARDOWN_TESTS, encoding="utf-8")
    cli = tmp_path / "cli"
    cli.write_text(FAKE_CLI, encoding="utf-8")
    cli.chmod(0o755)

    result = _run_session(tmp_path, "--test-iterations", "1", "-p", "no:rerunfailures")

    output = result.stdout + result.stderr
    assert result.returncode == 1, output
    debug = {name.split("[")[0]: files for name, files in _debug_files(tmp_path).items()}
    assert set(debug) == {"test_room_whose_teardown_fails", "test_leaves_a_cli_running"}, output
    [room] = debug["test_room_whose_teardown_fails"]
    assert room["failed"] is True
    assert room["reports"]["call"] == ""
    assert "RuntimeError: a forwarding rule is left" in room["reports"]["teardown"]
    assert room["room_cli_three"]["carol"] == {
        "stdout": [{"kind": "event", "type": "ready", "version": "zoë"}],
        "stderr": ["opening the microphone"],
    }
    assert re.search(r"test_room_whose_teardown_fails\[\S+\] profile=none$", result.stdout, re.M)
    [leak] = debug["test_leaves_a_cli_running"]
    assert leak["failed"] is True
    assert "CLI processes outlived their test and were killed" in leak["reports"]["teardown"]


DYING_WORKER_TESTS = """
import os
from pathlib import Path

from harness.process import CliProcess

HERE = Path(__file__).parent


async def test_takes_its_worker_down():
    cli = CliProcess(str(HERE / "cli"), None, 0, ["127.0.0.1"])
    await cli.start()
    await cli.expect_event(lambda event: event["type"] == "ready", 10)
    with (HERE / "cli-pids").open("a") as pids:
        pids.write(f"{cli.pid}\\n")
    # As a worker that the kernel kills when the machine has no memory or no task left.
    os.kill(os.getpid(), 9)


def test_passes():
    pass
"""


def test_worker_that_dies_is_a_failure_and_leaves_no_cli(tmp_path: Path) -> None:
    (tmp_path / "test_dying.py").write_text(DYING_WORKER_TESTS, encoding="utf-8")
    cli = tmp_path / "cli"
    cli.write_text(FAKE_CLI, encoding="utf-8")
    cli.chmod(0o755)

    result = _run_session(tmp_path, "--test-iterations", "1", workers=2)

    output = result.stdout + result.stderr
    assert result.returncode == 1, output
    summary = json.loads((tmp_path / "artifacts" / "test-outcomes.json").read_text())
    assert summary["counts"] == {"failed": 1, "passed": 1}, output
    [died] = [test for test in summary["tests"] if test["outcome"] == "failed"]
    assert "test_takes_its_worker_down" in died["nodeid"]
    # The test gets its two further attempts on new workers.
    assert died["failed_attempts"] == 3
    assert all("crashed while running" in reason for reason in died["failure_reasons"]), died
    clis = [int(pid) for pid in (tmp_path / "cli-pids").read_text().split()]
    assert len(clis) == 3
    assert not any(map(_is_running, clis)), "a CLI outlived its worker"


@pytest.mark.parametrize(("mode", "kept"), [("all", 2), ("failures", 0), ("none", 0)])
def test_session_keeps_the_artifacts_it_was_asked_for(
    tmp_path: Path, mode: str, kept: int
) -> None:
    (tmp_path / "test_two.py").write_text(
        "def test_dial():\n    pass\n\ndef test_hang_up():\n    pass\n", encoding="utf-8"
    )

    result = _run_session(tmp_path, "--test-iterations", "1", "--save-artifacts", mode)

    assert result.returncode == 0, result.stdout + result.stderr
    debug = [payload for files in _debug_files(tmp_path).values() for payload in files]
    assert len(debug) == kept
    assert not any(payload["failed"] for payload in debug)


def test_session_repeats_each_test_and_replays_the_order_of_a_seed(tmp_path: Path) -> None:
    names = [f"test_call_{index}" for index in range(6)]
    (tmp_path / "test_order.py").write_text(
        "\n".join(f"def {name}():\n    pass\n" for name in names), encoding="utf-8"
    )

    def order(*arguments: str, seed: str | None = None) -> list[str]:
        result = _run_session(tmp_path, "-v", *arguments, seed=seed)
        assert result.returncode == 0, result.stdout + result.stderr
        return re.findall(r"::(test_call_\d\[iter-\d\]) PASSED", result.stdout)

    in_file_order = order("--test-iterations", "2")
    shuffled = order("--test-iterations", "2", seed="hildegard")

    assert in_file_order == [f"{name}[iter-{index}]" for name in names for index in range(2)]
    assert shuffled != in_file_order
    assert sorted(shuffled) == sorted(in_file_order)
    assert order("--test-iterations", "2", seed="hildegard") == shuffled
    # A variable that is set and empty, as a workflow input that was left out, is no seed.
    assert order("--test-iterations", "2", seed="") == in_file_order
    # A run without the option repeats every test eight times.
    assert len(order()) == 8 * len(names)

    refused = _run_session(tmp_path, "--test-iterations", "-1")
    assert refused.returncode != 0
    assert "--test-iterations must be >= 1" in refused.stdout + refused.stderr


HANGING_SETUP_TESTS = """
import asyncio

import pytest

from harness.topology import TopologyManager
from harness.network_profiles import NETWORK_PROFILES
from tests import conftest as fixtures
from tests.conftest import topology

PROFILE = NETWORK_PROFILES[0]


class HangingTopology(TopologyManager):
    async def setup(self, num_clients, profile):
        self.client_namespaces = ["ns-hang-cli-0"]
        await asyncio.sleep(300)

    async def teardown(self):
        TEARDOWN


@pytest.fixture(autouse=True)
def hanging(monkeypatch):
    monkeypatch.setattr(fixtures, "TopologyManager", HangingTopology)


@pytest.mark.timeout(1)
@pytest.mark.parametrize("profile", [PROFILE], ids=lambda profile: profile.name)
async def test_call(topology, profile):
    pass
"""


@pytest.mark.parametrize(
    ("teardown", "cleanup"),
    [
        ("self.client_namespaces = []", "completed"),
        ("raise OSError('ip is gone')", "failed: ip is gone"),
    ],
    ids=["teardown works", "teardown fails"],
)
def test_setup_that_times_out_keeps_its_evidence(
    tmp_path: Path, teardown: str, cleanup: str
) -> None:
    (tmp_path / "test_hang.py").write_text(
        HANGING_SETUP_TESTS.replace("TEARDOWN", teardown), encoding="utf-8"
    )

    result = _run_session(tmp_path, "--test-iterations", "1", "-p", "no:rerunfailures")

    output = result.stdout + result.stderr
    assert result.returncode == 1, output
    errors = list((tmp_path / "artifacts").glob("*/setup-error.txt"))
    assert len(errors) == 1, output
    folder = errors[0].parent
    assert errors[0].read_text().strip(), "the setup error names no reason"
    assert json.loads((folder / "topology-context.json").read_text())["namespaces"] == [
        "ns-hang-cli-0"
    ]
    assert json.loads((folder / "cleanup.json").read_text()) == {"topology_teardown": cleanup}
