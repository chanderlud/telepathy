"""Runs a launcher with scripts in place of the commands it starts."""

from __future__ import annotations

import contextlib
import os
import signal
import subprocess
import time
from pathlib import Path

import pytest


def write_fake_command(path: Path, body: str) -> None:
    path.write_text(f"#!/usr/bin/env bash\n{body}\n", encoding="utf-8")
    path.chmod(0o755)


def skip_if_launcher_refuses_root(launcher: str) -> None:
    if launcher != "browser/run.sh" and os.geteuid() == 0:
        pytest.skip(f"{launcher} refuses to start as root")


def wait_for_line(process: subprocess.Popen, log: Path, line: str) -> None:
    deadline = time.monotonic() + 30
    while not (log.exists() and line in log.read_text(encoding="utf-8").splitlines()):
        assert time.monotonic() < deadline, f"the launcher never got to {line!r}"
        assert process.poll() is None, f"the launcher exited before {line!r}"
        time.sleep(0.02)


def read_pids(path: Path) -> list[int]:
    return [int(pid) for pid in path.read_text(encoding="utf-8").split()] if path.exists() else []


def kill_all(pids: list[int]) -> None:
    for pid in pids:
        with contextlib.suppress(ProcessLookupError):
            os.kill(pid, signal.SIGKILL)


def process_is_running(pid: int) -> bool:
    try:
        state = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0]
    except (FileNotFoundError, ProcessLookupError):
        return False
    return state not in {"Z", "X"}


def launcher_with_fake_commands(tmp_path: Path, launcher: str, tests_body: str) -> tuple[list[str], dict]:
    """The launcher's command line and environment, with stand-ins for what it calls."""
    commands = tmp_path / "commands"
    commands.mkdir()
    for command in ("cargo", "docker", "ip", "chown"):
        write_fake_command(commands / command, "exit 0")
    write_fake_command(commands / "sysctl", "echo 0")
    write_fake_command(
        commands / "sudo",
        'if [[ "$1" == -n ]]; then exit 0; fi\n'
        'if [[ "$1" == -E ]]; then shift; while [[ "$1" == *=* ]]; do shift; done; fi\n'
        'exec "$@"',
    )
    write_fake_command(
        commands / "python3",
        f'if [[ "$1" == *wait-for-discovery.py ]]; then exit 0; fi\n{tests_body}',
    )
    environment = os.environ | {
        "PATH": f"{commands}:{os.environ['PATH']}",
        "HOME": str(tmp_path),
        "TMPDIR": str(tmp_path),
        "SYSTEM_TEST_ARTIFACTS_DIR": str(tmp_path / "artifacts"),
        "BROWSER_TEST_ARTIFACTS_DIR": str(tmp_path / "artifacts"),
    }
    return [str(Path(__file__).parents[2] / launcher), "python3", "-m", "pytest"], environment


ALL_LAUNCHERS = ["run-in-user-namespace.sh", "run-privileged.sh", "browser/run.sh"]
COMPOSE_DOWN = f"docker compose -f {Path(__file__).parents[2] / 'docker-compose.yml'} down"


def launcher_that_logs(
    tmp_path: Path, launcher: str, tests_body: str = "exit 0"
) -> tuple[list[str], dict, Path]:
    """As launcher_with_fake_commands, with a log of what the launcher did to the host
    and with the two commands the user-namespace launcher reaches its tests through."""
    log = tmp_path / "log"
    command, environment = launcher_with_fake_commands(
        tmp_path, launcher, f'echo "tests started" >> "{log}"\n{tests_body}'
    )
    commands = tmp_path / "commands"
    for name in ("docker", "ip", "chown"):
        write_fake_command(commands / name, f'echo "{name} $*" >> "{log}"')
    write_fake_command(
        commands / "sysctl",
        f'if [[ "$1" == -n ]]; then echo 0; else echo "sysctl $*" >> "{log}"; fi',
    )
    write_fake_command(
        commands / "unshare",
        f'while [[ "$1" == --* ]]; do shift; done\necho $$ > "{tmp_path}/namespace-pid"\nexec "$@"',
    )
    write_fake_command(
        commands / "slirp4netns",
        f'echo $$ > "{tmp_path}/slirp-pid"; echo ready >&3; while true; do sleep 0.1; done',
    )
    return command, environment, log


def fail_docker(tmp_path: Path, log: Path, *subcommands: str) -> None:
    fails = " || ".join(f'" $* " == *" {subcommand} "*' for subcommand in subcommands)
    write_fake_command(
        tmp_path / "commands" / "docker",
        f'echo "docker $*" >> "{log}"\n'
        f'if [[ {fails} ]]; then echo "docker cannot do that" >&2; exit 1; fi',
    )


def nothing_is_left(tmp_path: Path) -> None:
    assert list(tmp_path.glob("telepathy-*-tests-*")) == [], "the state folder is left"
    started = read_pids(tmp_path / "namespace-pid") + read_pids(tmp_path / "slirp-pid")
    assert [pid for pid in started if process_is_running(pid)] == []
