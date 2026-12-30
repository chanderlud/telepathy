"""How the namespace runner runs its command and stops it."""

from __future__ import annotations

import os
import signal
import subprocess
import threading
import time
from pathlib import Path

import pytest

from harness.namespace_runner import RunnerInterrupted, _run_owned_command
from tests.launchers.stand_in_commands import kill_all, process_is_running, read_pids


def test_given_direct_runner_execution_when_no_launcher_identity_then_imports_and_fails_safely() -> None:
    runner = Path(__file__).parents[2] / "harness" / "namespace_runner.py"

    result = subprocess.run(
        ["python3", str(runner)],
        cwd=runner.parents[2],
        env={key: value for key, value in os.environ.items() if key != "TELEPATHY_HOST_UID"},
        capture_output=True,
        text=True,
        check=False,
        timeout=30,
    )

    assert result.returncode == 2
    assert "TELEPATHY_HOST_UID is missing" in result.stderr


@pytest.mark.parametrize(
    ("given", "says"),
    [
        ({"TELEPATHY_HOST_UID": "zoë"}, "TELEPATHY_HOST_UID is not an integer: 'zoë'"),
        ({}, "TELEPATHY_DISCOVERY_HOST and TELEPATHY_SLIRP_INTERFACE are required"),
        ({"TELEPATHY_DISCOVERY_HOST": "192.168.254.2"}, "TELEPATHY_SLIRP_INTERFACE are required"),
        ({"TELEPATHY_SLIRP_INTERFACE": "tp-slirp0"}, "TELEPATHY_DISCOVERY_HOST and"),
    ],
)
def test_runner_without_what_the_launcher_gives_it_says_what_is_missing(
    given: dict[str, str], says: str
) -> None:
    runner = Path(__file__).parents[2] / "harness" / "namespace_runner.py"
    from_launcher = ("TELEPATHY_HOST_UID", "TELEPATHY_DISCOVERY_HOST", "TELEPATHY_SLIRP_INTERFACE")
    environment = {key: value for key, value in os.environ.items() if key not in from_launcher}

    result = subprocess.run(
        ["python3", str(runner)],
        env=environment | {"TELEPATHY_HOST_UID": "1000"} | given,
        capture_output=True,
        text=True,
        check=False,
        timeout=30,
    )

    assert result.returncode == 2, result.stderr
    assert says in result.stderr


def _interrupt_once_started(started: Path, seconds: float = 0) -> threading.Thread:
    """Sends this process SIGTERM, as the launcher does, once the command has started,
    and goes on sending it for `seconds`. The runner has installed its handler by then."""

    def interrupt() -> None:
        while not started.exists():
            time.sleep(0.02)
        os.kill(os.getpid(), signal.SIGTERM)
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            time.sleep(0.001)
            os.kill(os.getpid(), signal.SIGTERM)

    thread = threading.Thread(target=interrupt, daemon=True)
    thread.start()
    return thread


@pytest.mark.parametrize("signals_for", [0, 0.4], ids=["one signal", "repeated signals"])
@pytest.mark.parametrize(
    ("on_term", "worker_on_term"),
    [("exit 143", "exit"), ("", ""), ("exit 143", "")],
    ids=["all stop", "all ignore SIGTERM", "only the worker ignores SIGTERM"],
)
def test_interrupted_runner_leaves_nothing_of_its_command_running(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    on_term: str,
    worker_on_term: str,
    signals_for: float,
) -> None:
    monkeypatch.setattr("harness.namespace_runner._INTERRUPT_GRACE_SECONDS", 0.5)
    if signals_for:
        send_to_group = os.killpg

        def interrupted_killpg(group: int, sent: signal.Signals) -> None:
            os.kill(os.getpid(), signal.SIGTERM)
            send_to_group(group, sent)

        monkeypatch.setattr("harness.namespace_runner.os.killpg", interrupted_killpg)
    pids = tmp_path / "pids"
    started = tmp_path / "started"
    # Stands in for pytest with a worker: the worker must be stopped too.
    script = (
        f"(trap '{worker_on_term}' TERM; echo $BASHPID >> '{pids}'; touch '{started}'; "
        "while true; do sleep 0.1; done) & "
        f"trap '{on_term}' TERM; echo $$ >> '{pids}'; while true; do sleep 0.1; done"
    )
    received = []
    # Takes the signals that arrive once the runner has put the handlers back.
    before = signal.signal(signal.SIGTERM, lambda *_: received.append(signal.SIGTERM))
    handlers = (signal.getsignal(signal.SIGTERM), signal.getsignal(signal.SIGINT))
    interrupter = _interrupt_once_started(started, signals_for)
    try:
        with pytest.raises(RunnerInterrupted):
            _run_owned_command(["bash", "-c", script], dict(os.environ))
        handlers_after = (signal.getsignal(signal.SIGTERM), signal.getsignal(signal.SIGINT))
        interrupter.join(timeout=5)
        deadline = time.monotonic() + 2
        while any(map(process_is_running, read_pids(pids))) and time.monotonic() < deadline:
            time.sleep(0.05)
        survivors = [pid for pid in read_pids(pids) if process_is_running(pid)]
    finally:
        interrupter.join(timeout=5)
        signal.signal(signal.SIGTERM, before)
        kill_all(read_pids(pids))

    assert survivors == []
    assert handlers_after == handlers


def test_signal_while_the_command_starts_stops_the_command(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    pids = tmp_path / "pids"
    start = subprocess.Popen

    def start_and_interrupt(*args, **kwargs) -> subprocess.Popen:
        process = start(*args, **kwargs)
        pids.write_text(str(process.pid), encoding="utf-8")
        os.kill(os.getpid(), signal.SIGTERM)
        return process

    monkeypatch.setattr("harness.namespace_runner.subprocess.Popen", start_and_interrupt)
    try:
        with pytest.raises(RunnerInterrupted):
            _run_owned_command(["sleep", "300"], dict(os.environ))
        survivors = [pid for pid in read_pids(pids) if process_is_running(pid)]
    finally:
        kill_all(read_pids(pids))

    assert survivors == []


def test_runner_returns_the_exit_status_of_its_command(tmp_path: Path) -> None:
    handlers = (signal.getsignal(signal.SIGTERM), signal.getsignal(signal.SIGINT))
    environment = dict(os.environ) | {"STATUS_FOR_THE_TEST": "9"}

    status = _run_owned_command(
        ["bash", "-c", f"pwd > '{tmp_path / 'cwd'}'; exit \"$STATUS_FOR_THE_TEST\""],
        environment,
    )

    assert status == 9, "the command did not get the environment"
    assert (tmp_path / "cwd").read_text().strip() == str(Path(__file__).parents[3])
    assert (signal.getsignal(signal.SIGTERM), signal.getsignal(signal.SIGINT)) == handlers
