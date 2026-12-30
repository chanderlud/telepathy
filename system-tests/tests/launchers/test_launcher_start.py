"""What a launcher needs, and that it runs no tests without it."""

from __future__ import annotations

import fcntl
import os
import stat
import subprocess
from pathlib import Path

import pytest

from tests.launchers.stand_in_commands import (
    ALL_LAUNCHERS,
    COMPOSE_DOWN,
    fail_docker,
    launcher_that_logs,
    nothing_is_left,
    skip_if_launcher_refuses_root,
    write_fake_command,
)


@pytest.mark.skipif(os.geteuid() != 0, reason="needs root to be refused")
@pytest.mark.parametrize("launcher", ["run-in-user-namespace.sh", "run-privileged.sh"])
def test_launcher_refuses_root_before_it_runs_anything(tmp_path: Path, launcher: str) -> None:
    """Every command it could start is a stand-in, so a launcher that goes on harms nothing."""
    commands = tmp_path / "commands"
    commands.mkdir()
    called = tmp_path / "called"
    for command in (
        "cargo", "docker", "flock", "ip", "iptables", "ping", "python3", "slirp4netns", "sudo",
        "sysctl", "tc", "unshare",
    ):  # fmt: skip
        write_fake_command(commands / command, f'echo {command} >> "{called}"; exit 1')
    home = tmp_path / "home"
    home.mkdir()

    result = subprocess.run(
        [str(Path(__file__).parents[2] / launcher), "python3", "-m", "pytest"],
        env=os.environ
        | {
            "PATH": f"{commands}:{os.environ['PATH']}",
            "HOME": str(home),
            "TMPDIR": str(tmp_path),
            "SYSTEM_TEST_ARTIFACTS_DIR": str(tmp_path / "artifacts"),
        },
        capture_output=True,
        text=True,
        check=False,
        timeout=60,
    )

    assert result.returncode == 2, result.stderr
    assert result.stderr != ""
    assert not called.exists(), called.read_text(encoding="utf-8")
    assert list(home.iterdir()) == []


@pytest.mark.parametrize("runtime_dir_set", [True, False])
@pytest.mark.parametrize(
    "launcher", ["run-in-user-namespace.sh", "run-privileged.sh", "browser/run.sh"]
)
def test_launchers_lock_a_file_only_their_user_can_replace(
    tmp_path: Path, launcher: str, runtime_dir_set: bool
) -> None:
    """Another account can create entries in a shared directory such as /tmp, so
    a lock there lets it block the tests or choose which file they open."""
    skip_if_launcher_refuses_root(launcher)

    commands = tmp_path / "commands"
    commands.mkdir()
    for command in ("cargo", "docker", "python3", "sudo"):
        write_fake_command(commands / command, "exit 0")
    write_fake_command(commands / "sysctl", "echo 0")
    write_fake_command(
        commands / "slirp4netns", "printf '1' >&3\nwhile true; do sleep 1; done"
    )
    write_fake_command(
        commands / "unshare",
        'while [[ "${1:-}" == --* ]]; do shift; done\nexec "$@"',
    )
    home = tmp_path / "home"
    home.mkdir()
    # Stands in for an entry another account created first. The launcher cannot
    # open a directory for writing, whoever owns it.
    shared = tmp_path / "shared"
    (shared / "telepathy-system-tests.lock").mkdir(parents=True)
    environment = os.environ | {
        "PATH": f"{commands}:{os.environ['PATH']}",
        "HOME": str(home),
        "TMPDIR": str(tmp_path),
        "SYSTEM_TEST_ARTIFACTS_DIR": str(tmp_path / "artifacts"),
        "BROWSER_TEST_ARTIFACTS_DIR": str(tmp_path / "artifacts"),
    }
    environment.pop("XDG_RUNTIME_DIR", None)
    if runtime_dir_set:
        environment["XDG_RUNTIME_DIR"] = str(shared)

    result = subprocess.run(
        [str(Path(__file__).parents[2] / launcher), "python3", "-m", "pytest"],
        env=environment,
        capture_output=True,
        text=True,
        check=False,
        timeout=60,
    )

    assert result.returncode == 0, result.stderr
    assert (home / ".cache" / "telepathy-system-tests.lock").is_file()


def test_given_unshare_denial_when_launcher_runs_then_it_keeps_diagnostic_artifact(
    tmp_path: Path,
) -> None:
    skip_if_launcher_refuses_root("run-in-user-namespace.sh")
    docker_log = tmp_path / "docker.log"
    write_fake_command(tmp_path / "cargo", "exit 0")
    write_fake_command(
        tmp_path / "docker", "printf '%s\\n' \"$*\" >> \"${DOCKER_LOG}\""
    )
    write_fake_command(
        tmp_path / "slirp4netns",
        "printf '1' >&3\n"
        "while true; do sleep 1; done",
    )
    write_fake_command(
        tmp_path / "unshare",
        "printf 'uid_map denied' >&2\n"
        "exit 1",
    )
    write_fake_command(tmp_path / "python3", "exit 0")
    launcher = Path(__file__).parents[2] / "run-in-user-namespace.sh"
    artifacts = tmp_path / "artifacts"

    result = subprocess.run(
        [str(launcher), "python3", "-m", "pytest"],
        cwd=launcher.parent,
        env=os.environ
        | {
            "PATH": f"{tmp_path}:{os.environ['PATH']}",
            "SYSTEM_TEST_ARTIFACTS_DIR": str(artifacts),
            "HOME": str(tmp_path),
            "TMPDIR": str(tmp_path),
            "DOCKER_LOG": str(docker_log),
        },
        capture_output=True,
        text=True,
        check=False,
        timeout=60,
    )

    assert result.returncode == 2
    assert "uid_map denied" in result.stderr
    assert "namespace runner failed; artifacts:" in result.stderr
    run_roots = list(artifacts.glob("run-*"))
    assert len(run_roots) == 1
    assert "uid_map denied" in (run_roots[0] / "runner.log").read_text(
        encoding="utf-8"
    )
    assert "down" in docker_log.read_text(encoding="utf-8")


@pytest.mark.parametrize(
    "launcher", ["run-in-user-namespace.sh", "run-privileged.sh", "browser/run.sh"]
)
def test_launcher_that_finds_the_lock_held_creates_nothing(tmp_path: Path, launcher: str) -> None:
    """A caller waits for the lock by starting the launcher again and again."""
    skip_if_launcher_refuses_root(launcher)

    commands = tmp_path / "commands"
    commands.mkdir()
    for command in ("cargo", "docker", "python3", "sudo", "slirp4netns", "unshare"):
        write_fake_command(commands / command, "exit 0")
    write_fake_command(commands / "sysctl", "echo 0")
    home = tmp_path / "home"
    (home / ".cache").mkdir(parents=True)
    scratch = tmp_path / "scratch"
    scratch.mkdir()

    with (home / ".cache" / "telepathy-system-tests.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        result = subprocess.run(
            [str(Path(__file__).parents[2] / launcher), "python3", "-m", "pytest"],
            env=os.environ
            | {
                "PATH": f"{commands}:{os.environ['PATH']}",
                "HOME": str(home),
                "TMPDIR": str(scratch),
                "SYSTEM_TEST_ARTIFACTS_DIR": str(tmp_path / "artifacts"),
                "BROWSER_TEST_ARTIFACTS_DIR": str(tmp_path / "artifacts"),
            },
            capture_output=True,
            text=True,
            check=False,
            timeout=60,
        )

    assert result.returncode == 2, result.stderr
    assert "another discovery Compose run holds" in result.stderr
    assert list(scratch.iterdir()) == []
    assert list((tmp_path / "artifacts").glob("run-*")) == []


@pytest.mark.parametrize("launcher", ALL_LAUNCHERS)
def test_launcher_whose_services_do_not_start_runs_no_tests(tmp_path: Path, launcher: str) -> None:
    skip_if_launcher_refuses_root(launcher)
    command, environment, log = launcher_that_logs(tmp_path, launcher)
    # The cleanup then begins with errexit still on, and has a step that fails too.
    fail_docker(tmp_path, log, "up", "down")

    result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=60)

    lines = log.read_text(encoding="utf-8").splitlines()
    assert result.returncode == 1, result.stderr
    assert "docker cannot do that" in result.stderr
    assert "tests started" not in lines
    assert COMPOSE_DOWN in lines
    nothing_is_left(tmp_path)


@pytest.mark.parametrize("launcher", ["run-privileged.sh", "browser/run.sh"])
def test_launcher_whose_services_never_answer_runs_no_tests(tmp_path: Path, launcher: str) -> None:
    skip_if_launcher_refuses_root(launcher)
    command, environment, log = launcher_that_logs(tmp_path, launcher)
    write_fake_command(
        tmp_path / "commands" / "python3",
        f'if [[ "$1" == *wait-for-discovery.py ]]; then exit 2; fi\necho "tests started" >> "{log}"',
    )

    result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=60)

    lines = log.read_text(encoding="utf-8").splitlines()
    assert result.returncode == 2, result.stderr
    assert "tests started" not in lines
    assert COMPOSE_DOWN in lines
    if launcher == "run-privileged.sh":
        assert "sysctl -w net.ipv4.ip_forward=0" in lines
    nothing_is_left(tmp_path)


@pytest.mark.parametrize(
    ("launcher", "missing", "says"),
    [
        ("run-in-user-namespace.sh", "docker", "Docker Compose v2 is required"),
        ("run-privileged.sh", "docker", "Docker Compose v2 is required"),
        ("run-privileged.sh", "sudo", "non-interactive sudo is required"),
    ],
)
def test_launcher_without_what_it_needs_says_so_and_touches_nothing(
    tmp_path: Path, launcher: str, missing: str, says: str
) -> None:
    skip_if_launcher_refuses_root(launcher)
    command, environment, log = launcher_that_logs(tmp_path, launcher)
    write_fake_command(tmp_path / "commands" / missing, f'echo "{missing} $*" >> "{log}"; exit 1')

    result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=60)

    lines = log.read_text(encoding="utf-8").splitlines()
    assert result.returncode == 2, result.stderr
    assert says in result.stderr
    # Only the question whether the command works.
    assert lines[-1] == {"docker": "docker compose version", "sudo": "sudo -n true"}[missing]
    assert "tests started" not in lines
    assert not (tmp_path / "artifacts").exists()
    assert not (tmp_path / ".cache").exists(), "the lock was taken"


def test_browser_launcher_without_a_command_shows_its_usage(tmp_path: Path) -> None:
    command, environment, log = launcher_that_logs(tmp_path, "browser/run.sh")

    result = subprocess.run(command[:1], env=environment, capture_output=True, text=True, timeout=60)

    assert result.returncode == 2
    assert "usage:" in result.stderr
    assert not log.exists(), "the launcher started something"
    assert not (tmp_path / ".cache").exists(), "the lock was taken"


@pytest.mark.parametrize(
    ("fault", "says"),
    [
        ("slirp4netns fails", "no tap device"),
        ("slirp4netns never gets ready", "slirp4netns did not become ready"),
        ("the namespace ends", "namespace runner failed; artifacts:"),
        ("the namespace never starts", "unshare child did not become ready"),
    ],
)
def test_namespace_launcher_whose_network_does_not_come_up_runs_no_tests(
    tmp_path: Path, fault: str, says: str
) -> None:
    skip_if_launcher_refuses_root("run-in-user-namespace.sh")
    command, environment, log = launcher_that_logs(tmp_path, "run-in-user-namespace.sh")
    commands = tmp_path / "commands"
    # The launcher counts its patience in sleeps.
    write_fake_command(commands / "sleep", "exec /bin/sleep 0.002")
    never_ready = f'echo $$ > "{tmp_path}/slirp-pid"; while true; do /bin/sleep 0.1; done'
    if fault == "slirp4netns fails":
        write_fake_command(commands / "slirp4netns", 'echo "no tap device"; exit 1')
    else:
        write_fake_command(commands / "slirp4netns", never_ready)
    if fault == "the namespace ends":
        # Reports that it started, as the real one does once it has its namespaces.
        write_fake_command(
            commands / "unshare",
            'while [[ "$1" == --* ]]; do shift; done\n'
            'echo $$ > "$5"; echo "the namespace is gone" >&2; exit 1',
        )
    if fault == "the namespace never starts":
        write_fake_command(
            commands / "unshare", f'echo $$ > "{tmp_path}/namespace-pid"; exec /bin/sleep 300'
        )

    result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=60)

    lines = log.read_text(encoding="utf-8").splitlines()
    assert result.returncode == 2, result.stderr
    assert says in result.stderr
    assert "tests started" not in lines
    assert COMPOSE_DOWN in lines
    nothing_is_left(tmp_path)
    [run] = (tmp_path / "artifacts").glob("run-*")
    assert [stat.S_IMODE(path.stat().st_mode) for path in (run.parent, run)] == [0o700, 0o700]
    if fault == "the namespace ends":
        assert "the namespace is gone" in result.stderr
