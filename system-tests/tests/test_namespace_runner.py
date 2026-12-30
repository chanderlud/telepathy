from __future__ import annotations

import contextlib
import ctypes
import fcntl
import os
import signal
import stat
import subprocess
import threading
import time
from pathlib import Path

import pytest

from harness.namespace_runner import (
    CommandError,
    NamespaceContext,
    PreflightError,
    RunnerInterrupted,
    SubprocessCommandRunner,
    _check_required_commands,
    _run_owned_command,
    configure_discovery_bridge,
    run_preflight,
)
from harness.topology import CLIENT_NETWORK


class RecordingRunner:
    """Record commands and inject one command failure when requested."""

    def __init__(self, failing_prefix: tuple[str, ...] | None = None) -> None:
        self.commands: list[tuple[str, ...]] = []
        self.failing_prefix = failing_prefix

    def run(self, command: tuple[str, ...]) -> None:
        self.commands.append(command)
        if self.failing_prefix is not None and command[: len(self.failing_prefix)] == self.failing_prefix:
            raise CommandError(
                command=command,
                returncode=1,
                stdout="",
                stderr="operation not permitted",
            )


def supported_context(kernel_release: str = "6.8.0-generic") -> NamespaceContext:
    return NamespaceContext(
        host_uid=1000,
        effective_uid=0,
        uid_map="         0       1000          1\n",
        kernel_release=kernel_release,
        discovery_host="192.168.254.2",
        slirp_interface="tp-slirp0",
    )


def test_preflight_builds_private_nested_topology_then_disposes_it() -> None:
    runner = RecordingRunner()

    run_preflight(runner, supported_context())

    assert runner.commands[:4] == [
        ("mount", "--make-rprivate", "/"),
        (
            "mount",
            "-t",
            "tmpfs",
            "-o",
            "mode=0755,nosuid,nodev,noexec",
            "tmpfs",
            "/run",
        ),
        ("mkdir", "-p", "-m", "0755", "/run/netns"),
        (
            "mount",
            "-t",
            "tmpfs",
            "-o",
            "mode=0755,nosuid,nodev,noexec",
            "tmpfs",
            "/run/netns",
        ),
    ]
    assert ("sysctl", "-w", "net.ipv4.ip_forward=1") in runner.commands
    netns_add_index = runner.commands.index(
        ("ip", "netns", "add", "telepathy-preflight")
    )
    assert netns_add_index > 1
    assert (
        "ip",
        "netns",
        "exec",
        "telepathy-preflight",
        "ip",
        "route",
        "replace",
        "default",
        "via",
        "198.18.0.1",
    ) in runner.commands
    assert (
        "iptables",
        "-A",
        "FORWARD",
        "-i",
        "tp-preflight0",
        "-j",
        "ACCEPT",
    ) in runner.commands
    assert (
        "iptables",
        "-A",
        "FORWARD",
        "-o",
        "tp-preflight0",
        "-j",
        "ACCEPT",
    ) in runner.commands
    assert (
        "tc",
        "qdisc",
        "replace",
        "dev",
        "tp-preflight0",
        "root",
        "netem",
        "delay",
        "1ms",
    ) in runner.commands
    assert runner.commands[-5:] == [
        (
            "tc",
            "qdisc",
            "del",
            "dev",
            "tp-preflight0",
            "root",
        ),
        (
            "iptables",
            "-D",
            "FORWARD",
            "-o",
            "tp-preflight0",
            "-j",
            "ACCEPT",
        ),
        (
            "iptables",
            "-D",
            "FORWARD",
            "-i",
            "tp-preflight0",
            "-j",
            "ACCEPT",
        ),
        ("ip", "link", "del", "tp-preflight0"),
        ("ip", "netns", "del", "telepathy-preflight"),
    ]


def test_preflight_cleans_created_state_when_capability_probe_fails() -> None:
    runner = RecordingRunner(failing_prefix=("tc", "qdisc", "replace"))

    with pytest.raises(PreflightError, match="tc netem capability"):
        run_preflight(runner, supported_context())

    assert ("ip", "link", "del", "tp-preflight0") in runner.commands
    assert ("ip", "netns", "del", "telepathy-preflight") in runner.commands


def test_preflight_error_names_wsl_and_failed_command() -> None:
    runner = RecordingRunner(failing_prefix=("mount", "--make-rprivate"))

    with pytest.raises(PreflightError) as failure:
        run_preflight(runner, supported_context("5.15.153.1-microsoft-standard-WSL2"))

    message = str(failure.value)
    assert "WSL" in message
    assert "private mount propagation" in message
    assert "mount --make-rprivate /" in message
    assert "exit 1" in message
    assert "operation not permitted" in message


def test_preflight_rejects_unmapped_root_before_mount_commands() -> None:
    runner = RecordingRunner()
    context = NamespaceContext(
        host_uid=1000,
        effective_uid=1000,
        uid_map="      1000       1000          1\n",
        kernel_release="6.8.0-generic",
        discovery_host="192.168.254.2",
        slirp_interface="tp-slirp0",
    )

    with pytest.raises(PreflightError, match="mapped root identity"):
        run_preflight(runner, context)

    assert runner.commands == []


def test_preflight_creates_missing_netns_mountpoint_inside_private_namespace() -> None:
    runner = RecordingRunner()
    context = NamespaceContext(
        host_uid=1000,
        effective_uid=0,
        uid_map="         0       1000          1\n",
        kernel_release="6.8.0-generic",
        discovery_host="192.168.254.2",
        slirp_interface="tp-slirp0",
    )

    run_preflight(runner, context)

    mkdir_index = runner.commands.index(("mkdir", "-p", "-m", "0755", "/run/netns"))
    mount_index = runner.commands.index(
        (
            "mount",
            "-t",
            "tmpfs",
            "-o",
            "mode=0755,nosuid,nodev,noexec",
            "tmpfs",
            "/run/netns",
        )
    )
    assert mkdir_index < mount_index


def test_preflight_reports_each_missing_required_command(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    def resolve_command(command: str) -> str | None:
        return None if command == "tc" else f"/usr/bin/{command}"

    monkeypatch.setattr("harness.namespace_runner.shutil.which", resolve_command)

    with pytest.raises(PreflightError, match="missing from PATH: tc"):
        _check_required_commands("native Linux")


def test_discovery_bridge_validates_slirp_and_masquerades_nested_clients() -> None:
    runner = RecordingRunner()

    configure_discovery_bridge(runner, supported_context())

    assert runner.commands == [
        ("ip", "link", "show", "dev", "tp-slirp0"),
        ("ip", "route", "get", "192.168.254.2"),
        (
            "iptables",
            "-t",
            "nat",
            "-A",
            "POSTROUTING",
            "-s",
            str(CLIENT_NETWORK),
            "-o",
            "tp-slirp0",
            "-j",
            "MASQUERADE",
        ),
    ]


def _write_fake_command(path: Path, body: str) -> None:
    path.write_text(f"#!/usr/bin/env bash\n{body}\n", encoding="utf-8")
    path.chmod(0o755)


def _skip_if_launcher_refuses_root(launcher: str) -> None:
    if launcher != "browser/run.sh" and os.geteuid() == 0:
        pytest.skip(f"{launcher} refuses to start as root")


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
        _write_fake_command(commands / command, f'echo {command} >> "{called}"; exit 1')
    home = tmp_path / "home"
    home.mkdir()

    result = subprocess.run(
        [str(Path(__file__).parents[1] / launcher), "python3", "-m", "pytest"],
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
    _skip_if_launcher_refuses_root(launcher)

    commands = tmp_path / "commands"
    commands.mkdir()
    for command in ("cargo", "docker", "python3", "sudo"):
        _write_fake_command(commands / command, "exit 0")
    _write_fake_command(commands / "sysctl", "echo 0")
    _write_fake_command(
        commands / "slirp4netns", "printf '1' >&3\nwhile true; do sleep 1; done"
    )
    _write_fake_command(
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
        [str(Path(__file__).parents[1] / launcher), "python3", "-m", "pytest"],
        env=environment,
        capture_output=True,
        text=True,
        check=False,
        timeout=60,
    )

    assert result.returncode == 0, result.stderr
    assert (home / ".cache" / "telepathy-system-tests.lock").is_file()


def test_shell_launcher_bridges_compose_through_slirp_and_preserves_seed(
    tmp_path: Path,
) -> None:
    _skip_if_launcher_refuses_root("run-in-user-namespace.sh")
    docker_log = tmp_path / "docker.log"
    _write_fake_command(tmp_path / "cargo", "exit 0")
    _write_fake_command(
        tmp_path / "docker",
        "printf '%s\\n' \"$*\" >> \"${DOCKER_LOG}\"\n"
        "if [[ \"$*\" == *logs* ]]; then printf 'compose logs\\n'; fi",
    )
    _write_fake_command(
        tmp_path / "slirp4netns",
        "printf '1' >&3\n"
        "while true; do sleep 1; done",
    )
    _write_fake_command(
        tmp_path / "unshare",
        "while [[ \"${1:-}\" == --* ]]; do shift; done\n"
        "exec \"$@\"",
    )
    _write_fake_command(
        tmp_path / "python3",
        "printf 'discovery=%s\\n' \"${TELEPATHY_DISCOVERY_HOST}\"\n"
        "printf 'interface=%s\\n' \"${TELEPATHY_SLIRP_INTERFACE}\"\n"
        "printf 'seed=%s\\n' \"${SYSTEM_TEST_ORDER_SEED}\"\n"
        "printf 'artifacts=%s\\n' \"${SYSTEM_TEST_ARTIFACTS_DIR}\"\n"
        "printf 'args=%s\\n' \"$*\"",
    )
    launcher = Path(__file__).parents[1] / "run-in-user-namespace.sh"
    artifacts = tmp_path / "artifacts"
    environment = os.environ | {
        "PATH": f"{tmp_path}:{os.environ['PATH']}",
        "SYSTEM_TEST_ORDER_SEED": "seed-4821",
        "SYSTEM_TEST_ARTIFACTS_DIR": str(artifacts),
        "HOME": str(tmp_path),
        "TMPDIR": str(tmp_path),
        "DOCKER_LOG": str(docker_log),
    }

    result = subprocess.run(
        [str(launcher), "python3", "-m", "pytest", "tests/test_topology.py"],
        cwd=launcher.parent,
        env=environment,
        capture_output=True,
        text=True,
        check=False,
        timeout=60,
    )

    assert result.returncode == 0, result.stderr
    assert result.stdout.splitlines()[:3] == [
        "discovery=192.168.254.2",
        "interface=tp-slirp0",
        "seed=seed-4821",
    ]
    run_roots = list(artifacts.glob("run-*"))
    assert len(run_roots) == 1
    assert f"artifacts={run_roots[0]}" in result.stdout
    assert result.stdout.endswith(
        "namespace_runner.py -- python3 -m pytest tests/test_topology.py\n"
    )
    docker_commands = docker_log.read_text(encoding="utf-8")
    assert "up -d --wait" in docker_commands
    assert "logs --no-color iroh-relay" in docker_commands
    assert "logs --no-color iroh-dns-server" in docker_commands
    assert "down" in docker_commands
    assert (run_roots[0] / "relay.log").read_text(encoding="utf-8") == "compose logs\n"
    assert (run_roots[0] / "dns.log").read_text(encoding="utf-8") == "compose logs\n"


def test_given_unshare_denial_when_launcher_runs_then_it_keeps_diagnostic_artifact(
    tmp_path: Path,
) -> None:
    _skip_if_launcher_refuses_root("run-in-user-namespace.sh")
    docker_log = tmp_path / "docker.log"
    _write_fake_command(tmp_path / "cargo", "exit 0")
    _write_fake_command(
        tmp_path / "docker", "printf '%s\\n' \"$*\" >> \"${DOCKER_LOG}\""
    )
    _write_fake_command(
        tmp_path / "slirp4netns",
        "printf '1' >&3\n"
        "while true; do sleep 1; done",
    )
    _write_fake_command(
        tmp_path / "unshare",
        "printf 'uid_map denied' >&2\n"
        "exit 1",
    )
    _write_fake_command(tmp_path / "python3", "exit 0")
    launcher = Path(__file__).parents[1] / "run-in-user-namespace.sh"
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


def test_privileged_launcher_keeps_compose_caller_owned_and_sudos_only_pytest(
    tmp_path: Path,
) -> None:
    if os.geteuid() == 0 or os.environ.get("TELEPATHY_DISCOVERY_HOST") is not None:
        pytest.skip("privileged wrapper test requires an unprivileged calling user")

    docker_log = tmp_path / "docker.log"
    sudo_log = tmp_path / "sudo.log"
    _write_fake_command(tmp_path / "cargo", "exit 0")
    _write_fake_command(
        tmp_path / "docker",
        "printf '%s\\n' \"$*\" >> \"${DOCKER_LOG}\"\n"
        "if [[ \"$*\" == *logs* ]]; then printf 'compose logs\\n'; fi",
    )
    _write_fake_command(
        tmp_path / "sysctl",
        "if [[ \"$1\" == '-n' ]]; then printf '0\\n'; else printf '%s\\n' \"$*\" >> \"${SYSCTL_LOG}\"; fi",
    )
    _write_fake_command(
        tmp_path / "sudo",
        "printf '%s\\n' \"$*\" >> \"${SUDO_LOG}\"\n"
        "if [[ \"$*\" == '-n true' ]]; then exit 0; fi\n"
        "if [[ \"$1\" == '-E' ]]; then\n"
        "  shift\n"
        "  while [[ \"$1\" == *=* ]]; do shift; done\n"
        "  printf 'privileged-command=%s\\n' \"$*\"\n"
        "fi",
    )
    _write_fake_command(
        tmp_path / "python3",
        "if [[ \"$1\" == *wait-for-discovery.py ]]; then exit 0; fi\n"
        "printf 'unexpected-python=%s\\n' \"$*\"\n"
        "exit 1",
    )
    launcher = Path(__file__).parents[1] / "run-privileged.sh"
    artifacts = tmp_path / "artifacts"

    result = subprocess.run(
        [str(launcher), "python3", "-m", "pytest", "system-tests/tests"],
        cwd=launcher.parent,
        env=os.environ
        | {
            "PATH": f"{tmp_path}:{os.environ['PATH']}",
            "SYSTEM_TEST_ARTIFACTS_DIR": str(artifacts),
            "HOME": str(tmp_path),
            "TMPDIR": str(tmp_path),
            "DOCKER_LOG": str(docker_log),
            "SUDO_LOG": str(sudo_log),
            "SYSCTL_LOG": str(tmp_path / "sysctl.log"),
        },
        capture_output=True,
        text=True,
        check=False,
        timeout=60,
    )

    assert result.returncode == 0, result.stderr
    assert result.stdout.splitlines() == [
        "privileged-command=python3 -m pytest system-tests/tests"
    ]
    assert "system-test artifacts:" in result.stderr
    run_roots = list(artifacts.glob("run-*"))
    assert len(run_roots) == 1
    assert (run_roots[0] / "runner.log").read_text(
        encoding="utf-8"
    ) == "pytest exit status: 0\n"
    sudo_commands = sudo_log.read_text(encoding="utf-8")
    assert "-n true" in sudo_commands
    assert "sysctl -w net.ipv4.ip_forward=1" in sudo_commands
    assert "-E SYSTEM_TEST_ARTIFACTS_DIR=" in sudo_commands
    assert "chown -R" in sudo_commands
    docker_commands = docker_log.read_text(encoding="utf-8")
    assert "up -d --wait" in docker_commands
    assert "down" in docker_commands


def test_given_direct_runner_execution_when_no_launcher_identity_then_imports_and_fails_safely() -> None:
    runner = Path(__file__).parents[1] / "harness" / "namespace_runner.py"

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
    runner = Path(__file__).parents[1] / "harness" / "namespace_runner.py"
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


@pytest.mark.parametrize(
    "launcher", ["run-in-user-namespace.sh", "run-privileged.sh", "browser/run.sh"]
)
def test_launcher_that_finds_the_lock_held_creates_nothing(tmp_path: Path, launcher: str) -> None:
    """A caller waits for the lock by starting the launcher again and again."""
    _skip_if_launcher_refuses_root(launcher)

    commands = tmp_path / "commands"
    commands.mkdir()
    for command in ("cargo", "docker", "python3", "sudo", "slirp4netns", "unshare"):
        _write_fake_command(commands / command, "exit 0")
    _write_fake_command(commands / "sysctl", "echo 0")
    home = tmp_path / "home"
    (home / ".cache").mkdir(parents=True)
    scratch = tmp_path / "scratch"
    scratch.mkdir()

    with (home / ".cache" / "telepathy-system-tests.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        result = subprocess.run(
            [str(Path(__file__).parents[1] / launcher), "python3", "-m", "pytest"],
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


@pytest.mark.parametrize("tests_stop", [True, False], ids=["tests stop", "tests ignore SIGTERM"])
@pytest.mark.parametrize(("sent", "status"), [(signal.SIGTERM, 143), (signal.SIGINT, 130)])
@pytest.mark.parametrize(
    "launcher", ["run-in-user-namespace.sh", "run-privileged.sh", "browser/run.sh"]
)
def test_terminated_launcher_stops_its_tests_and_cleans_up(
    tmp_path: Path, launcher: str, sent: signal.Signals, status: int, tests_stop: bool
) -> None:
    """Bash runs a trap only once the foreground command has ended, so a launcher that
    waited for pytest in the foreground ignored the signal until the tests were done."""
    _skip_if_launcher_refuses_root(launcher)

    commands = tmp_path / "commands"
    commands.mkdir()
    log = tmp_path / "log"
    _write_fake_command(commands / "cargo", "exit 0")
    _write_fake_command(commands / "docker", f'printf "docker %s\\n" "$*" >> "{log}"')
    _write_fake_command(
        commands / "sysctl",
        f'if [[ "$1" == -n ]]; then echo 0; else printf "sysctl %s\\n" "$*" >> "{log}"; fi',
    )
    # Runs the command as sudo does, and passes a signal on by being that command.
    _write_fake_command(
        commands / "sudo",
        'if [[ "$1" == -n ]]; then exit 0; fi\n'
        'if [[ "$1" == -E ]]; then shift; while [[ "$1" == *=* ]]; do shift; done; fi\n'
        'exec "$@"',
    )
    for command in ("ip", "chown"):
        _write_fake_command(commands / command, f'printf "{command} %s\\n" "$*" >> "{log}"')
    # The user-namespace launcher reaches its tests through these two.
    _write_fake_command(
        commands / "unshare",
        'while [[ "$1" == --* ]]; do shift; done\nexec "$@"',
    )
    slirp_pid = tmp_path / "slirp-pid"
    _write_fake_command(
        commands / "slirp4netns",
        f'echo $$ > "{slirp_pid}"; echo ready >&3; while true; do sleep 0.1; done',
    )
    # The launcher counts its grace period in sleeps of one second.
    _write_fake_command(
        commands / "sleep",
        f'if [[ "$1" == 1 ]]; then echo "waited a second" >> "{log}"; fi\nexec /bin/sleep 0.01',
    )
    pids = tmp_path / "pids"
    on_term = f'printf "tests stopped\\n" >> "{log}"; kill "$worker"; exit 143' if tests_stop else ""
    _write_fake_command(
        commands / "python3",
        'if [[ "$1" == *wait-for-discovery.py ]]; then exit 0; fi\n'
        f"trap '{on_term}' TERM\n"
        '/bin/sleep 300 & worker=$!\n'
        f'echo "$worker" > "{pids}"; echo $$ >> "{pids}"\n'
        f'printf "tests started\\n" >> "{log}"\n'
        "while true; do sleep 0.1; done",
    )
    with (tmp_path / "stderr").open("wb") as stderr:
        process = subprocess.Popen(
            [str(Path(__file__).parents[1] / launcher), "python3", "-m", "pytest"],
            env=os.environ
            | {
                "PATH": f"{commands}:{os.environ['PATH']}",
                "HOME": str(tmp_path),
                "TMPDIR": str(tmp_path),
                "SYSTEM_TEST_ARTIFACTS_DIR": str(tmp_path / "artifacts"),
                "BROWSER_TEST_ARTIFACTS_DIR": str(tmp_path / "artifacts"),
            },
            stdout=subprocess.DEVNULL,
            stderr=stderr,
            # A pytest that was started as a background job of a script ignores SIGINT,
            # and bash cannot trap a signal that was ignored when it started.
            preexec_fn=lambda: signal.signal(sent, signal.SIG_DFL),
        )
    try:
        deadline = time.monotonic() + 30
        while not (log.exists() and "tests started" in log.read_text(encoding="utf-8")):
            assert time.monotonic() < deadline, "the launcher never started the tests"
            assert process.poll() is None, "the launcher exited before the tests started"
            time.sleep(0.05)

        process.send_signal(sent)
        exit_status = process.wait(timeout=30)
        started = _read_pids(pids) + _read_pids(slirp_pid)
        survivors = [pid for pid in started if _process_is_running(pid)]
    finally:
        process.kill()
        process.wait()
        _kill_all(_read_pids(pids) + _read_pids(slirp_pid))

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == status
    assert survivors == [], "the tests outlived their launcher"
    assert ("tests stopped" in lines) == tests_stop
    killed = "had to be killed" in (tmp_path / "stderr").read_text(encoding="utf-8")
    assert killed == (not tests_stop)
    assert list(tmp_path.glob("telepathy-*-tests-*")) == [], "the state folder is left"
    if launcher == "run-privileged.sh":
        # The host gets back what the launcher changed.
        assert "ip addr del 192.168.253.1/32 dev lo" in lines
        assert lines.index("sysctl -w net.ipv4.ip_forward=1") < lines.index(
            "sysctl -w net.ipv4.ip_forward=0"
        )
        assert any(line.startswith("chown -R ") for line in lines)
    compose_down = f"docker compose -f {Path(__file__).parents[1] / 'docker-compose.yml'} down"
    assert compose_down in lines
    if tests_stop:
        assert lines.index("tests stopped") < lines.index(compose_down)
        assert lines.count("waited a second") < 30, "the launcher waited out its grace period"


@pytest.mark.parametrize("second", [signal.SIGTERM, signal.SIGINT])
@pytest.mark.parametrize(
    "launcher", ["run-in-user-namespace.sh", "run-privileged.sh", "browser/run.sh"]
)
def test_second_signal_does_not_cut_the_cleanup_short(
    tmp_path: Path, launcher: str, second: signal.Signals
) -> None:
    _skip_if_launcher_refuses_root(launcher)
    log = tmp_path / "log"
    command, environment = _launcher_with_fake_commands(
        tmp_path, launcher, f'echo "tests started" >> "{log}"; while true; do sleep 0.1; done'
    )
    commands = tmp_path / "commands"
    may_finish = tmp_path / "may-finish"
    _write_fake_command(
        commands / "docker",
        'if [[ "$*" == *" down" ]]; then\n'
        f'  echo "services stopping" >> "{log}"\n'
        f'  while [[ ! -e "{may_finish}" ]]; do sleep 0.02; done\n'
        f'  echo "services stopped" >> "{log}"\n'
        "fi",
    )
    for name in ("ip", "sysctl"):
        _write_fake_command(commands / name, f'echo "{name} $*" >> "{log}"; echo 0')
    # The user-namespace launcher reaches its tests through these two.
    _write_fake_command(
        commands / "unshare",
        'while [[ "$1" == --* ]]; do shift; done\nexec "$@"',
    )
    _write_fake_command(
        commands / "slirp4netns", "echo ready >&3; while true; do sleep 0.1; done"
    )

    process = subprocess.Popen(
        command, env=environment, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
    )
    try:
        _wait_for_line(process, log, "tests started")
        process.send_signal(signal.SIGTERM)
        _wait_for_line(process, log, "services stopping")
        process.send_signal(second)
        may_finish.touch()
        exit_status = process.wait(timeout=30)
    finally:
        may_finish.touch()
        process.kill()
        process.wait()

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == 143
    assert "services stopped" in lines
    assert list(tmp_path.glob("telepathy-*-tests-*")) == [], "the state folder is left"
    if launcher == "run-privileged.sh":
        assert "ip addr del 192.168.253.1/32 dev lo" in lines
        assert "sysctl -w net.ipv4.ip_forward=0" in lines


def _wait_for_line(process: subprocess.Popen, log: Path, line: str) -> None:
    deadline = time.monotonic() + 30
    while not (log.exists() and line in log.read_text(encoding="utf-8").splitlines()):
        assert time.monotonic() < deadline, f"the launcher never got to {line!r}"
        assert process.poll() is None, f"the launcher exited before {line!r}"
        time.sleep(0.02)


def _read_pids(path: Path) -> list[int]:
    return [int(pid) for pid in path.read_text(encoding="utf-8").split()] if path.exists() else []


def _kill_all(pids: list[int]) -> None:
    for pid in pids:
        with contextlib.suppress(ProcessLookupError):
            os.kill(pid, signal.SIGKILL)


def _process_is_running(pid: int) -> bool:
    try:
        state = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0]
    except (FileNotFoundError, ProcessLookupError):
        return False
    return state not in {"Z", "X"}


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
        while any(map(_process_is_running, _read_pids(pids))) and time.monotonic() < deadline:
            time.sleep(0.05)
        survivors = [pid for pid in _read_pids(pids) if _process_is_running(pid)]
    finally:
        interrupter.join(timeout=5)
        signal.signal(signal.SIGTERM, before)
        _kill_all(_read_pids(pids))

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
        survivors = [pid for pid in _read_pids(pids) if _process_is_running(pid)]
    finally:
        _kill_all(_read_pids(pids))

    assert survivors == []


def test_runner_returns_the_exit_status_of_its_command(tmp_path: Path) -> None:
    handlers = (signal.getsignal(signal.SIGTERM), signal.getsignal(signal.SIGINT))
    environment = dict(os.environ) | {"STATUS_FOR_THE_TEST": "9"}

    status = _run_owned_command(
        ["bash", "-c", f"pwd > '{tmp_path / 'cwd'}'; exit \"$STATUS_FOR_THE_TEST\""],
        environment,
    )

    assert status == 9, "the command did not get the environment"
    assert (tmp_path / "cwd").read_text().strip() == str(Path(__file__).parents[2])
    assert (signal.getsignal(signal.SIGTERM), signal.getsignal(signal.SIGINT)) == handlers


def test_command_runner_reports_how_a_command_failed() -> None:
    runner = SubprocessCommandRunner()

    runner.run(("true",))
    with pytest.raises(CommandError) as failed:
        runner.run(("bash", "-c", "echo to-stdout; echo to-stderr >&2; exit 3"))
    assert (failed.value.returncode, failed.value.stdout, failed.value.stderr) == (
        3,
        "to-stdout\n",
        "to-stderr\n",
    )
    assert str(failed.value).endswith("(exit 3): to-stderr")

    with pytest.raises(CommandError) as missing:
        runner.run(("telepathy-no-such-command",))
    assert missing.value.returncode is None
    assert "telepathy-no-such-command" in str(missing.value)


def test_command_runner_gives_up_on_a_command_that_hangs(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr("harness.namespace_runner._COMMAND_TIMEOUT_SECONDS", 0.2)

    with pytest.raises(CommandError) as hung:
        SubprocessCommandRunner().run(("sleep", "30"))

    assert hung.value.returncode is None
    assert str(hung.value) == "sleep 30 (timed out): no command output"


@pytest.mark.parametrize(
    ("effective_uid", "uid_map", "problem"),
    [
        (0, "         0       1000          1\n", None),
        (0, "0 1000 1\n1 100000 65536\n", None),
        (1000, "         0       1000          1\n", "effective uid is 1000"),
        (0, "         0       1001          1\n", "expected effective uid 0 mapped to host uid 1000"),
        (0, "         0       1000      65536\n", "expected effective uid 0 mapped to host uid 1000"),
        (0, "         1       1000          1\n", "expected effective uid 0 mapped to host uid 1000"),
        (0, "", "expected effective uid 0 mapped to host uid 1000"),
        (0, "zero 1000 1\n", "invalid /proc/self/uid_map"),
    ],
)
def test_preflight_wants_root_mapped_to_the_calling_user(
    effective_uid: int, uid_map: str, problem: str | None
) -> None:
    context = NamespaceContext(
        host_uid=1000,
        effective_uid=effective_uid,
        uid_map=uid_map,
        kernel_release="6.8.0-generic",
        discovery_host="192.168.254.2",
        slirp_interface="tp-slirp0",
    )
    runner = RecordingRunner()

    if problem is None:
        run_preflight(runner, context)
        assert runner.commands
        return
    with pytest.raises(PreflightError, match="mapped root identity") as refused:
        run_preflight(runner, context)
    assert problem in str(refused.value)
    assert runner.commands == []


def test_preflight_cleanup_failure_is_reported_unless_a_probe_already_failed() -> None:
    cleanup_fails = RecordingRunner(failing_prefix=("ip", "netns", "del"))
    with pytest.raises(PreflightError, match="nested topology cleanup") as failure:
        run_preflight(cleanup_fails, supported_context())
    assert "ip netns del telepathy-preflight (exit 1)" in str(failure.value)
    # The other cleanup steps still ran.
    assert ("ip", "link", "del", "tp-preflight0") in cleanup_fails.commands

    class ProbeAndCleanupFail(RecordingRunner):
        def run(self, command: tuple[str, ...]) -> None:
            self.commands.append(command)
            if command[:3] in (("tc", "qdisc", "replace"), ("ip", "netns", "del")):
                raise CommandError(command, 1, "", "operation not permitted")

    with pytest.raises(PreflightError, match="tc netem capability"):
        run_preflight(ProbeAndCleanupFail(), supported_context())



def _launcher_with_fake_commands(tmp_path: Path, launcher: str, tests_body: str) -> tuple[list[str], dict]:
    """The launcher's command line and environment, with stand-ins for what it calls."""
    commands = tmp_path / "commands"
    commands.mkdir()
    for command in ("cargo", "docker", "ip", "chown"):
        _write_fake_command(commands / command, "exit 0")
    _write_fake_command(commands / "sysctl", "echo 0")
    _write_fake_command(
        commands / "sudo",
        'if [[ "$1" == -n ]]; then exit 0; fi\n'
        'if [[ "$1" == -E ]]; then shift; while [[ "$1" == *=* ]]; do shift; done; fi\n'
        'exec "$@"',
    )
    _write_fake_command(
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
    return [str(Path(__file__).parents[1] / launcher), "python3", "-m", "pytest"], environment


@pytest.mark.parametrize("launcher", ["run-privileged.sh", "browser/run.sh"])
def test_launcher_hands_its_input_to_the_tests(tmp_path: Path, launcher: str) -> None:
    """A debugger in the tests reads the terminal the launcher was started from."""
    _skip_if_launcher_refuses_root(launcher)
    typed = tmp_path / "typed"
    command, environment = _launcher_with_fake_commands(
        tmp_path, launcher, f'read -r line; printf "%s" "$line" > "{typed}"; exit 7'
    )

    result = subprocess.run(
        command, env=environment, input="continue\n", capture_output=True, text=True, timeout=60
    )

    assert result.returncode == 7, result.stderr
    assert typed.read_text(encoding="utf-8") == "continue"


@pytest.mark.parametrize("launcher", ["run-privileged.sh", "browser/run.sh"])
def test_launcher_without_an_input_still_runs_the_tests(tmp_path: Path, launcher: str) -> None:
    _skip_if_launcher_refuses_root(launcher)
    ran = tmp_path / "ran"
    command, environment = _launcher_with_fake_commands(
        tmp_path, launcher, f'touch "{ran}"; exit 0'
    )

    result = subprocess.run(
        command,
        env=environment,
        # Closed, as "<&-" leaves it.
        preexec_fn=lambda: os.close(0),
        capture_output=True,
        text=True,
        timeout=60,
    )

    assert result.returncode == 0, result.stderr
    assert ran.exists()


ALL_LAUNCHERS = ["run-in-user-namespace.sh", "run-privileged.sh", "browser/run.sh"]
COMPOSE_DOWN = f"docker compose -f {Path(__file__).parents[1] / 'docker-compose.yml'} down"


def _launcher_that_logs(
    tmp_path: Path, launcher: str, tests_body: str = "exit 0"
) -> tuple[list[str], dict, Path]:
    """As _launcher_with_fake_commands, with a log of what the launcher did to the host
    and with the two commands the user-namespace launcher reaches its tests through."""
    log = tmp_path / "log"
    command, environment = _launcher_with_fake_commands(
        tmp_path, launcher, f'echo "tests started" >> "{log}"\n{tests_body}'
    )
    commands = tmp_path / "commands"
    for name in ("docker", "ip", "chown"):
        _write_fake_command(commands / name, f'echo "{name} $*" >> "{log}"')
    _write_fake_command(
        commands / "sysctl",
        f'if [[ "$1" == -n ]]; then echo 0; else echo "sysctl $*" >> "{log}"; fi',
    )
    _write_fake_command(
        commands / "unshare",
        f'while [[ "$1" == --* ]]; do shift; done\necho $$ > "{tmp_path}/namespace-pid"\nexec "$@"',
    )
    _write_fake_command(
        commands / "slirp4netns",
        f'echo $$ > "{tmp_path}/slirp-pid"; echo ready >&3; while true; do sleep 0.1; done',
    )
    return command, environment, log


def _fail_docker(tmp_path: Path, log: Path, *subcommands: str) -> None:
    fails = " || ".join(f'" $* " == *" {subcommand} "*' for subcommand in subcommands)
    _write_fake_command(
        tmp_path / "commands" / "docker",
        f'echo "docker $*" >> "{log}"\n'
        f'if [[ {fails} ]]; then echo "docker cannot do that" >&2; exit 1; fi',
    )


def _nothing_is_left(tmp_path: Path) -> None:
    assert list(tmp_path.glob("telepathy-*-tests-*")) == [], "the state folder is left"
    started = _read_pids(tmp_path / "namespace-pid") + _read_pids(tmp_path / "slirp-pid")
    assert [pid for pid in started if _process_is_running(pid)] == []


@pytest.mark.parametrize("launcher", ALL_LAUNCHERS)
def test_launcher_whose_services_do_not_start_runs_no_tests(tmp_path: Path, launcher: str) -> None:
    _skip_if_launcher_refuses_root(launcher)
    command, environment, log = _launcher_that_logs(tmp_path, launcher)
    # The cleanup then begins with errexit still on, and has a step that fails too.
    _fail_docker(tmp_path, log, "up", "down")

    result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=60)

    lines = log.read_text(encoding="utf-8").splitlines()
    assert result.returncode == 1, result.stderr
    assert "docker cannot do that" in result.stderr
    assert "tests started" not in lines
    assert COMPOSE_DOWN in lines
    _nothing_is_left(tmp_path)


@pytest.mark.parametrize("launcher", ["run-privileged.sh", "browser/run.sh"])
def test_launcher_whose_services_never_answer_runs_no_tests(tmp_path: Path, launcher: str) -> None:
    _skip_if_launcher_refuses_root(launcher)
    command, environment, log = _launcher_that_logs(tmp_path, launcher)
    _write_fake_command(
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
    _nothing_is_left(tmp_path)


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
    _skip_if_launcher_refuses_root(launcher)
    command, environment, log = _launcher_that_logs(tmp_path, launcher)
    _write_fake_command(tmp_path / "commands" / missing, f'echo "{missing} $*" >> "{log}"; exit 1')

    result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=60)

    lines = log.read_text(encoding="utf-8").splitlines()
    assert result.returncode == 2, result.stderr
    assert says in result.stderr
    # Only the question whether the command works.
    assert lines[-1] == {"docker": "docker compose version", "sudo": "sudo -n true"}[missing]
    assert "tests started" not in lines
    assert not (tmp_path / "artifacts").exists()
    assert not (tmp_path / ".cache").exists(), "the lock was taken"


@pytest.mark.parametrize("launcher", ALL_LAUNCHERS)
def test_launcher_does_not_wait_for_tests_that_bash_lost_track_of(
    tmp_path: Path, launcher: str
) -> None:
    """Bash can lose the end of a background job when a trap interrupts the wait for it,
    as a Ctrl-C for the launcher and the tests alike does. It lists the job as running
    from then on. That race cannot be forced, so this replaces "jobs" with one that never
    forgets a job."""
    _skip_if_launcher_refuses_root(launcher)
    log = tmp_path / "log"
    command, environment, _ = _launcher_that_logs(
        tmp_path,
        launcher,
        f"""trap 'echo "tests stopped" >> "{log}"; exit 143' TERM\n"""
        "while true; do sleep 0.1; done",
    )
    seen = tmp_path / "seen-jobs"
    forgetful = tmp_path / "jobs.sh"
    forgetful.write_text(
        f'jobs() {{ builtin jobs "$@" >> "{seen}"; sort -u "{seen}"; }}\n', encoding="utf-8"
    )
    # The launcher counts its grace period in sleeps of one second.
    _write_fake_command(
        tmp_path / "commands" / "sleep",
        f'if [[ "$1" == 1 ]]; then echo "waited a second" >> "{log}"; fi\nexec /bin/sleep 0.01',
    )

    with (tmp_path / "stderr").open("wb") as stderr:
        process = subprocess.Popen(
            command,
            env=environment | {"BASH_ENV": str(forgetful)},
            stdout=subprocess.DEVNULL,
            stderr=stderr,
        )
    try:
        _wait_for_line(process, log, "tests started")
        process.send_signal(signal.SIGTERM)
        exit_status = process.wait(timeout=30)
    finally:
        process.kill()
        process.wait()

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == 143
    assert "tests stopped" in lines
    assert lines.count("waited a second") < 30, "the launcher waited out its grace period"
    assert "had to be killed" not in (tmp_path / "stderr").read_text(encoding="utf-8")
    _nothing_is_left(tmp_path)


@pytest.mark.parametrize("tests_end", [True, False], ids=["the tests end", "the tests go on"])
@pytest.mark.parametrize("launcher", ALL_LAUNCHERS)
def test_launcher_kills_what_its_tests_leave_running(
    tmp_path: Path, launcher: str, tests_end: bool
) -> None:
    """A process two levels below the tests. When the tests end at SIGTERM, it is no longer
    below the launcher's job. When they go on, they can start it after the launcher looked."""
    _skip_if_launcher_refuses_root(launcher)
    left_running = tmp_path / "left-running-pid"
    log = tmp_path / "log"
    leave_one_running = (
        f'( ( echo "$BASHPID" > "{left_running}"; while true; do /bin/sleep 0.1; done ) & wait ) &'
    )
    if tests_end:
        tests = (
            f"{leave_one_running}\n"
            f"""trap 'echo "tests stopped" >> "{log}"; exit 143' TERM\n"""
            f'while [[ ! -s "{left_running}" ]]; do /bin/sleep 0.01; done\n'
        )
        # Bash runs the trap at once in "wait", so the tests are gone right after the signal.
        go_on = "wait"
    else:
        tests = f"trap '{leave_one_running}' TERM\n"
        go_on = "while true; do /bin/sleep 0.1; done"
    command, environment, _ = _launcher_that_logs(
        tmp_path,
        launcher,
        f'{tests}echo "ready for the signal" >> "{log}"\n{go_on}',
    )
    # The launcher counts its grace period in sleeps of one second.
    _write_fake_command(
        tmp_path / "commands" / "sleep",
        f'if [[ "$1" == 1 ]]; then echo "waited a second" >> "{log}"; fi\nexec /bin/sleep 0.01',
    )

    with (tmp_path / "stderr").open("wb") as stderr:
        process = subprocess.Popen(
            command, env=environment, stdout=subprocess.DEVNULL, stderr=stderr
        )
    try:
        _wait_for_line(process, log, "ready for the signal")
        process.send_signal(signal.SIGTERM)
        exit_status = process.wait(timeout=30)
        survivors = [pid for pid in _read_pids(left_running) if _process_is_running(pid)]
    finally:
        process.kill()
        process.wait()
        _kill_all(_read_pids(left_running))

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == 143
    assert ("tests stopped" in lines) == tests_end
    assert survivors == [], "a process of the tests outlived the launcher"
    assert lines.count("waited a second") >= 30, "it was not given the grace period"
    stderr_text = (tmp_path / "stderr").read_text(encoding="utf-8")
    assert "the tests had to be killed after 30 seconds." in stderr_text
    assert COMPOSE_DOWN in lines
    _nothing_is_left(tmp_path)


@pytest.mark.parametrize("launcher", ALL_LAUNCHERS)
def test_launcher_does_not_wait_for_a_process_that_nobody_collected(
    tmp_path: Path, launcher: str
) -> None:
    """A process that has ended stays in the process table until its parent collects it.
    The first process of a container can leave that undone for the processes it inherits,
    and here this process inherits them and does."""
    _skip_if_launcher_refuses_root(launcher)
    log = tmp_path / "log"
    command, environment, _ = _launcher_that_logs(
        tmp_path,
        launcher,
        "/bin/sleep 300 & worker=$!\n"
        f"""trap 'echo "tests stopped" >> "{log}"; kill "$worker"; exit 143' TERM\n"""
        f'echo "ready for the signal" >> "{log}"\n'
        "while true; do /bin/sleep 0.1; done",
    )
    # The launcher counts its grace period in sleeps of one second.
    _write_fake_command(
        tmp_path / "commands" / "sleep",
        f'if [[ "$1" == 1 ]]; then echo "waited a second" >> "{log}"; fi\nexec /bin/sleep 0.01',
    )
    libc = ctypes.CDLL(None, use_errno=True)
    inherit_orphans = 36  # PR_SET_CHILD_SUBREAPER
    assert libc.prctl(inherit_orphans, 1, 0, 0, 0) == 0, os.strerror(ctypes.get_errno())

    try:
        with (tmp_path / "stderr").open("wb") as stderr:
            process = subprocess.Popen(
                command, env=environment, stdout=subprocess.DEVNULL, stderr=stderr
            )
        try:
            _wait_for_line(process, log, "ready for the signal")
            process.send_signal(signal.SIGTERM)
            exit_status = process.wait(timeout=30)
        finally:
            process.kill()
            process.wait()
    finally:
        libc.prctl(inherit_orphans, 0, 0, 0, 0)
        with contextlib.suppress(ChildProcessError):
            while os.waitpid(-1, os.WNOHANG) != (0, 0):
                pass

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == 143
    assert "tests stopped" in lines
    assert lines.count("waited a second") < 30, "the launcher waited out its grace period"
    assert "had to be killed" not in (tmp_path / "stderr").read_text(encoding="utf-8")
    _nothing_is_left(tmp_path)


def test_namespace_launcher_kills_a_slirp4netns_that_ignores_its_signal(tmp_path: Path) -> None:
    _skip_if_launcher_refuses_root("run-in-user-namespace.sh")
    command, environment, log = _launcher_that_logs(tmp_path, "run-in-user-namespace.sh")
    commands = tmp_path / "commands"
    _write_fake_command(
        commands / "slirp4netns",
        f"""trap '' TERM INT\necho $$ > "{tmp_path}/slirp-pid"; echo ready >&3\n"""
        "while true; do /bin/sleep 0.1; done",
    )
    # The launcher counts its grace period in sleeps of one second.
    _write_fake_command(
        commands / "sleep",
        f'if [[ "$1" == 1 ]]; then echo "waited a second" >> "{log}"; fi\nexec /bin/sleep 0.01',
    )

    with (tmp_path / "stderr").open("wb") as stderr:
        process = subprocess.Popen(
            command, env=environment, stdout=subprocess.DEVNULL, stderr=stderr
        )
    try:
        exit_status = process.wait(timeout=30)
        survivors = [pid for pid in _read_pids(tmp_path / "slirp-pid") if _process_is_running(pid)]
    finally:
        process.kill()
        process.wait()
        _kill_all(_read_pids(tmp_path / "slirp-pid"))

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == 0
    assert "tests started" in lines
    assert survivors == [], "slirp4netns outlived the launcher"
    assert lines.count("waited a second") == 30
    stderr_text = (tmp_path / "stderr").read_text(encoding="utf-8")
    assert "slirp4netns had to be killed after 30 seconds." in stderr_text
    assert COMPOSE_DOWN in lines
    _nothing_is_left(tmp_path)


def test_browser_launcher_without_a_command_shows_its_usage(tmp_path: Path) -> None:
    command, environment, log = _launcher_that_logs(tmp_path, "browser/run.sh")

    result = subprocess.run(command[:1], env=environment, capture_output=True, text=True, timeout=60)

    assert result.returncode == 2
    assert "usage:" in result.stderr
    assert not log.exists(), "the launcher started something"
    assert not (tmp_path / ".cache").exists(), "the lock was taken"


@pytest.mark.parametrize("launcher", ALL_LAUNCHERS)
def test_cleanup_goes_on_after_a_step_that_fails(tmp_path: Path, launcher: str) -> None:
    _skip_if_launcher_refuses_root(launcher)
    command, environment, log = _launcher_that_logs(tmp_path, launcher, "exit 7")
    _fail_docker(tmp_path, log, "logs", "down")

    result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=60)

    lines = log.read_text(encoding="utf-8").splitlines()
    assert result.returncode == 7, result.stderr
    assert "docker cannot do that" in result.stderr
    after_down = lines[lines.index(COMPOSE_DOWN) + 1 :]
    if launcher == "run-privileged.sh":
        assert after_down[:2] == ["ip addr del 192.168.253.1/32 dev lo", "sysctl -w net.ipv4.ip_forward=0"]
        assert after_down[2].startswith("chown -R ")
    _nothing_is_left(tmp_path)
    [run] = (tmp_path / "artifacts").glob("run-*")
    assert (run / "relay.log").is_file() and (run / "dns.log").is_file()


@pytest.mark.parametrize("sudo_keeps_the_environment", [True, False])
def test_privileged_launcher_gives_the_tests_their_settings_and_keeps_its_record(
    tmp_path: Path, sudo_keeps_the_environment: bool
) -> None:
    _skip_if_launcher_refuses_root("run-privileged.sh")
    seen = tmp_path / "seen"
    names = (
        "SYSTEM_TEST_ARTIFACTS_DIR TELEPATHY_DISCOVERY_LOG_DIR SYSTEM_TEST_ORDER_SEED "
        "SYSTEM_TEST_WORKERS RUST_LOG TELEPATHY_CLI_WORKER_THREADS TELEPATHY_DISCOVERY_HOST"
    )
    command, environment, _ = _launcher_that_logs(
        tmp_path,
        "run-privileged.sh",
        f'for name in {names}; do echo "$name=${{!name-unset}}" >> "{seen}"; done; exit 7',
    )
    if not sudo_keeps_the_environment:
        # Some sudo policies refuse -E and pass on only what the command line names.
        _write_fake_command(
            tmp_path / "commands" / "sudo",
            'if [[ "$1" != -E ]]; then exit 0; fi\n'
            "shift; named=()\n"
            'while [[ "$1" == *=* ]]; do named+=("$1"); shift; done\n'
            'exec env -i PATH="$PATH" "${named[@]}" "$@"',
        )
    environment |= {
        "SYSTEM_TEST_ORDER_SEED": "seed-ø",
        "SYSTEM_TEST_WORKERS": "3",
        "RUST_LOG": "telepathy=debug",
        "TELEPATHY_CLI_WORKER_THREADS": "2",
        # Left from a run under the user-namespace launcher.
        "TELEPATHY_DISCOVERY_HOST": "192.168.254.2",
    }

    result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=60)

    assert result.returncode == 7, result.stderr
    [run] = (tmp_path / "artifacts").glob("run-*")
    assert seen.read_text(encoding="utf-8").splitlines() == [
        f"SYSTEM_TEST_ARTIFACTS_DIR={run}",
        f"TELEPATHY_DISCOVERY_LOG_DIR={run}",
        "SYSTEM_TEST_ORDER_SEED=seed-ø",
        "SYSTEM_TEST_WORKERS=3",
        "RUST_LOG=telepathy=debug",
        "TELEPATHY_CLI_WORKER_THREADS=2",
        "TELEPATHY_DISCOVERY_HOST=unset",
    ]
    assert (run / "runner.log").read_text(encoding="utf-8") == "pytest exit status: 7\n"
    assert f"system-test artifacts: {run}" in result.stderr
    assert (run / "relay.log").is_file() and (run / "dns.log").is_file()
    # The output of a CLI holds the keys of the test identities.
    assert [stat.S_IMODE(path.stat().st_mode) for path in (run.parent, run)] == [0o700, 0o700]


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
    _skip_if_launcher_refuses_root("run-in-user-namespace.sh")
    command, environment, log = _launcher_that_logs(tmp_path, "run-in-user-namespace.sh")
    commands = tmp_path / "commands"
    # The launcher counts its patience in sleeps.
    _write_fake_command(commands / "sleep", "exec /bin/sleep 0.002")
    never_ready = f'echo $$ > "{tmp_path}/slirp-pid"; while true; do /bin/sleep 0.1; done'
    if fault == "slirp4netns fails":
        _write_fake_command(commands / "slirp4netns", 'echo "no tap device"; exit 1')
    else:
        _write_fake_command(commands / "slirp4netns", never_ready)
    if fault == "the namespace ends":
        # Reports that it started, as the real one does once it has its namespaces.
        _write_fake_command(
            commands / "unshare",
            'while [[ "$1" == --* ]]; do shift; done\n'
            'echo $$ > "$5"; echo "the namespace is gone" >&2; exit 1',
        )
    if fault == "the namespace never starts":
        _write_fake_command(
            commands / "unshare", f'echo $$ > "{tmp_path}/namespace-pid"; exec /bin/sleep 300'
        )

    result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=60)

    lines = log.read_text(encoding="utf-8").splitlines()
    assert result.returncode == 2, result.stderr
    assert says in result.stderr
    assert "tests started" not in lines
    assert COMPOSE_DOWN in lines
    _nothing_is_left(tmp_path)
    [run] = (tmp_path / "artifacts").glob("run-*")
    assert [stat.S_IMODE(path.stat().st_mode) for path in (run.parent, run)] == [0o700, 0o700]
    if fault == "the namespace ends":
        assert "the namespace is gone" in result.stderr
