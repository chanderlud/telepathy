"""How the network namespace is checked, and connected to the services."""

from __future__ import annotations

import pytest

from harness.namespace import (
    CommandError,
    NamespaceContext,
    PreflightError,
    SubprocessCommandRunner,
    check_required_commands,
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

    monkeypatch.setattr("harness.namespace.shutil.which", resolve_command)

    with pytest.raises(PreflightError, match="missing from PATH: tc"):
        check_required_commands("native Linux")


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
    monkeypatch.setattr("harness.namespace._COMMAND_TIMEOUT_SECONDS", 0.2)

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
