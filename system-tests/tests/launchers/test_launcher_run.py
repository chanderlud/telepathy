"""What a launcher gives to the tests and how it runs them."""

from __future__ import annotations

import os
import stat
import subprocess
from pathlib import Path

import pytest

from tests.launchers.stand_in_commands import (
    launcher_that_logs,
    launcher_with_fake_commands,
    skip_if_launcher_refuses_root,
    write_fake_command,
)


def test_shell_launcher_bridges_compose_through_slirp_and_preserves_seed(
    tmp_path: Path,
) -> None:
    skip_if_launcher_refuses_root("run-in-user-namespace.sh")
    docker_log = tmp_path / "docker.log"
    write_fake_command(tmp_path / "cargo", "exit 0")
    write_fake_command(
        tmp_path / "docker",
        "printf '%s\\n' \"$*\" >> \"${DOCKER_LOG}\"\n"
        "if [[ \"$*\" == *logs* ]]; then printf 'compose logs\\n'; fi",
    )
    write_fake_command(
        tmp_path / "slirp4netns",
        "printf '1' >&3\n"
        "while true; do sleep 1; done",
    )
    write_fake_command(
        tmp_path / "unshare",
        "while [[ \"${1:-}\" == --* ]]; do shift; done\n"
        "exec \"$@\"",
    )
    write_fake_command(
        tmp_path / "python3",
        "printf 'discovery=%s\\n' \"${TELEPATHY_DISCOVERY_HOST}\"\n"
        "printf 'interface=%s\\n' \"${TELEPATHY_SLIRP_INTERFACE}\"\n"
        "printf 'seed=%s\\n' \"${SYSTEM_TEST_ORDER_SEED}\"\n"
        "printf 'artifacts=%s\\n' \"${SYSTEM_TEST_ARTIFACTS_DIR}\"\n"
        "printf 'args=%s\\n' \"$*\"",
    )
    launcher = Path(__file__).parents[2] / "run-in-user-namespace.sh"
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
        [str(launcher), "python3", "-m", "pytest", "tests/harness/test_topology.py"],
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
        "namespace_runner.py -- python3 -m pytest tests/harness/test_topology.py\n"
    )
    docker_commands = docker_log.read_text(encoding="utf-8")
    assert "up -d --wait" in docker_commands
    assert "logs --no-color iroh-relay" in docker_commands
    assert "logs --no-color iroh-dns-server" in docker_commands
    assert "down" in docker_commands
    assert (run_roots[0] / "relay.log").read_text(encoding="utf-8") == "compose logs\n"
    assert (run_roots[0] / "dns.log").read_text(encoding="utf-8") == "compose logs\n"


def test_privileged_launcher_keeps_compose_caller_owned_and_sudos_only_pytest(
    tmp_path: Path,
) -> None:
    if os.geteuid() == 0 or os.environ.get("TELEPATHY_DISCOVERY_HOST") is not None:
        pytest.skip("privileged wrapper test requires an unprivileged calling user")

    docker_log = tmp_path / "docker.log"
    sudo_log = tmp_path / "sudo.log"
    write_fake_command(tmp_path / "cargo", "exit 0")
    write_fake_command(
        tmp_path / "docker",
        "printf '%s\\n' \"$*\" >> \"${DOCKER_LOG}\"\n"
        "if [[ \"$*\" == *logs* ]]; then printf 'compose logs\\n'; fi",
    )
    write_fake_command(
        tmp_path / "sysctl",
        "if [[ \"$1\" == '-n' ]]; then printf '0\\n'; else printf '%s\\n' \"$*\" >> \"${SYSCTL_LOG}\"; fi",
    )
    write_fake_command(
        tmp_path / "sudo",
        "printf '%s\\n' \"$*\" >> \"${SUDO_LOG}\"\n"
        "if [[ \"$*\" == '-n true' ]]; then exit 0; fi\n"
        "if [[ \"$1\" == '-E' ]]; then\n"
        "  shift\n"
        "  while [[ \"$1\" == *=* ]]; do shift; done\n"
        "  printf 'privileged-command=%s\\n' \"$*\"\n"
        "fi",
    )
    write_fake_command(
        tmp_path / "python3",
        "if [[ \"$1\" == *wait-for-discovery.py ]]; then exit 0; fi\n"
        "printf 'unexpected-python=%s\\n' \"$*\"\n"
        "exit 1",
    )
    launcher = Path(__file__).parents[2] / "run-privileged.sh"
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


@pytest.mark.parametrize("launcher", ["run-privileged.sh", "browser/run.sh"])
def test_launcher_hands_its_input_to_the_tests(tmp_path: Path, launcher: str) -> None:
    """A debugger in the tests reads the terminal the launcher was started from."""
    skip_if_launcher_refuses_root(launcher)
    typed = tmp_path / "typed"
    command, environment = launcher_with_fake_commands(
        tmp_path, launcher, f'read -r line; printf "%s" "$line" > "{typed}"; exit 7'
    )

    result = subprocess.run(
        command, env=environment, input="continue\n", capture_output=True, text=True, timeout=60
    )

    assert result.returncode == 7, result.stderr
    assert typed.read_text(encoding="utf-8") == "continue"


@pytest.mark.parametrize("launcher", ["run-privileged.sh", "browser/run.sh"])
def test_launcher_without_an_input_still_runs_the_tests(tmp_path: Path, launcher: str) -> None:
    skip_if_launcher_refuses_root(launcher)
    ran = tmp_path / "ran"
    command, environment = launcher_with_fake_commands(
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


@pytest.mark.parametrize("sudo_keeps_the_environment", [True, False])
def test_privileged_launcher_gives_the_tests_their_settings_and_keeps_its_record(
    tmp_path: Path, sudo_keeps_the_environment: bool
) -> None:
    skip_if_launcher_refuses_root("run-privileged.sh")
    seen = tmp_path / "seen"
    names = (
        "SYSTEM_TEST_ARTIFACTS_DIR TELEPATHY_DISCOVERY_LOG_DIR SYSTEM_TEST_ORDER_SEED "
        "SYSTEM_TEST_WORKERS RUST_LOG TELEPATHY_CLI_WORKER_THREADS TELEPATHY_DISCOVERY_HOST"
    )
    command, environment, _ = launcher_that_logs(
        tmp_path,
        "run-privileged.sh",
        f'for name in {names}; do echo "$name=${{!name-unset}}" >> "{seen}"; done; exit 7',
    )
    if not sudo_keeps_the_environment:
        # Some sudo policies refuse -E and pass on only what the command line names.
        write_fake_command(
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
