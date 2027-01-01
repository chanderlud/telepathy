"""Checks the network namespace that a launcher made, and connects it to the services."""

from __future__ import annotations

import os
import platform
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Final, Protocol

from harness.topology import CLIENT_NETWORK

_COMMAND_TIMEOUT_SECONDS: Final = 10.0
_NETNS_NAME: Final = "telepathy-preflight"
_ROOT_INTERFACE: Final = "tp-preflight0"
_PEER_INTERFACE: Final = "tp-preflight1"
_REQUIRED_COMMANDS: Final = ("mount", "ip", "iptables", "ping", "tc")
_DISCOVERY_HOST_ENV: Final = "TELEPATHY_DISCOVERY_HOST"
_SLIRP_INTERFACE_ENV: Final = "TELEPATHY_SLIRP_INTERFACE"


@dataclass(frozen=True, slots=True)
class CommandError(Exception):
    command: tuple[str, ...]
    returncode: int | None
    stdout: str
    stderr: str

    def __str__(self) -> str:
        status = "timed out" if self.returncode is None else f"exit {self.returncode}"
        detail = self.stderr.strip() or self.stdout.strip() or "no command output"
        return f"{' '.join(self.command)} ({status}): {detail}"


@dataclass(frozen=True, slots=True)
class PreflightError(Exception):
    environment: str
    prerequisite: str
    detail: str

    def __str__(self) -> str:
        return (
            f"unsupported {self.environment}: {self.prerequisite} failed\n"
            f"{self.detail}\n"
            "Enable unprivileged user namespaces and Slirp on this host, as described in "
            "docs/SYSTEM-TESTS.md."
        )


@dataclass(frozen=True, slots=True)
class NamespaceContext:
    host_uid: int
    effective_uid: int
    uid_map: str
    kernel_release: str
    discovery_host: str
    slirp_interface: str

    @property
    def environment(self) -> str:
        return "WSL" if "microsoft" in self.kernel_release.casefold() else "native Linux"


@dataclass(frozen=True, slots=True)
class _ProbeStep:
    prerequisite: str
    command: tuple[str, ...]
    cleanup: tuple[str, ...] | None = None


class CommandRunner(Protocol):
    def run(self, command: tuple[str, ...]) -> None: ...


class SubprocessCommandRunner:
    def run(self, command: tuple[str, ...]) -> None:
        try:
            result = subprocess.run(
                command,
                capture_output=True,
                text=True,
                check=False,
                timeout=_COMMAND_TIMEOUT_SECONDS,
            )
        except subprocess.TimeoutExpired as error:
            stdout = error.stdout if isinstance(error.stdout, str) else ""
            stderr = error.stderr if isinstance(error.stderr, str) else ""
            raise CommandError(command, None, stdout, stderr) from error
        except OSError as error:
            raise CommandError(command, None, "", str(error)) from error

        if result.returncode != 0:
            raise CommandError(
                command=command,
                returncode=result.returncode,
                stdout=result.stdout,
                stderr=result.stderr,
            )


def _require(
    runner: CommandRunner,
    context: NamespaceContext,
    step: _ProbeStep,
) -> None:
    try:
        runner.run(step.command)
    except CommandError as error:
        raise PreflightError(
            context.environment, step.prerequisite, str(error)
        ) from error


def _validate_context(context: NamespaceContext) -> None:
    expected_mapping = (0, context.host_uid, 1)
    try:
        mappings = [
            tuple(int(field) for field in line.split())
            for line in context.uid_map.splitlines()
        ]
    except ValueError as error:
        raise PreflightError(
            context.environment,
            "mapped root identity",
            f"invalid /proc/self/uid_map: {context.uid_map!r}",
        ) from error

    if context.effective_uid != 0 or expected_mapping not in mappings:
        raise PreflightError(
            context.environment,
            "mapped root identity",
            f"expected effective uid 0 mapped to host uid {context.host_uid}; "
            f"effective uid is {context.effective_uid}, uid_map is {context.uid_map!r}",
        )


def _cleanup_probe(
    runner: CommandRunner,
    context: NamespaceContext,
    commands: list[tuple[str, ...]],
) -> None:
    first_error: CommandError | None = None
    for command in reversed(commands):
        try:
            runner.run(command)
        except CommandError as error:
            if first_error is None:
                first_error = error
    if first_error is not None and sys.exception() is None:
        raise PreflightError(
            context.environment,
            "nested topology cleanup",
            str(first_error),
        ) from first_error


def _probe_nested_topology(runner: CommandRunner, context: NamespaceContext) -> None:
    netns = ("ip", "netns", "exec", _NETNS_NAME)
    forward_input = ("iptables", "-A", "FORWARD", "-i", _ROOT_INTERFACE, "-j", "ACCEPT")
    forward_output = ("iptables", "-A", "FORWARD", "-o", _ROOT_INTERFACE, "-j", "ACCEPT")
    steps = (
        _ProbeStep(
            "nested network namespace capability",
            ("ip", "netns", "add", _NETNS_NAME),
            ("ip", "netns", "del", _NETNS_NAME),
        ),
        _ProbeStep(
            "veth capability",
            ("ip", "link", "add", _ROOT_INTERFACE, "type", "veth", "peer", "name", _PEER_INTERFACE),
            ("ip", "link", "del", _ROOT_INTERFACE),
        ),
        _ProbeStep(
            "nested veth capability",
            ("ip", "link", "set", _PEER_INTERFACE, "netns", _NETNS_NAME),
        ),
        _ProbeStep(
            "veth address capability",
            ("ip", "addr", "add", "198.18.0.1/30", "dev", _ROOT_INTERFACE),
        ),
        _ProbeStep("veth link capability", ("ip", "link", "set", _ROOT_INTERFACE, "up")),
        _ProbeStep("nested route capability", (*netns, "ip", "link", "set", "lo", "up")),
        _ProbeStep(
            "nested route capability",
            (*netns, "ip", "addr", "add", "198.18.0.2/30", "dev", _PEER_INTERFACE),
        ),
        _ProbeStep("nested route capability", (*netns, "ip", "link", "set", _PEER_INTERFACE, "up")),
        _ProbeStep(
            "nested route capability",
            (*netns, "ip", "route", "replace", "default", "via", "198.18.0.1"),
        ),
        _ProbeStep(
            "iptables forwarding capability", forward_input, ("iptables", "-D", *forward_input[2:])
        ),
        _ProbeStep(
            "iptables forwarding capability", forward_output, ("iptables", "-D", *forward_output[2:])
        ),
        _ProbeStep(
            "tc netem capability",
            ("tc", "qdisc", "replace", "dev", _ROOT_INTERFACE, "root", "netem", "delay", "1ms"),
            ("tc", "qdisc", "del", "dev", _ROOT_INTERFACE, "root"),
        ),
    )
    cleanup: list[tuple[str, ...]] = []
    try:
        for step in steps:
            _require(runner, context, step)
            if step.cleanup is not None:
                cleanup.append(step.cleanup)
    finally:
        _cleanup_probe(runner, context, cleanup)


def run_preflight(runner: CommandRunner, context: NamespaceContext) -> None:
    _validate_context(context)
    _require(
        runner,
        context,
        _ProbeStep(
            "private mount propagation", ("mount", "--make-rprivate", "/")
        ),
    )
    _require(
        runner,
        context,
        _ProbeStep(
            "private /run mount",
            (
                "mount",
                "-t",
                "tmpfs",
                "-o",
                "mode=0755,nosuid,nodev,noexec",
                "tmpfs",
                "/run",
            ),
        ),
    )
    _require(
        runner,
        context,
        _ProbeStep(
            "private /run/netns directory",
            ("mkdir", "-p", "-m", "0755", "/run/netns"),
        ),
    )
    _require(
        runner,
        context,
        _ProbeStep(
            "private /run/netns mount",
            (
                "mount",
                "-t",
                "tmpfs",
                "-o",
                "mode=0755,nosuid,nodev,noexec",
                "tmpfs",
                "/run/netns",
            ),
        ),
    )
    _require(
        runner,
        context,
        _ProbeStep(
            "outer loopback capability", ("ip", "link", "set", "lo", "up")
        ),
    )
    _require(
        runner,
        context,
        _ProbeStep(
            "outer forwarding capability", ("sysctl", "-w", "net.ipv4.ip_forward=1")
        ),
    )
    _probe_nested_topology(runner, context)


def configure_discovery_bridge(runner: CommandRunner, context: NamespaceContext) -> None:
    """Route nested test clients through Slirp to host-network Compose services."""
    _require(
        runner,
        context,
        _ProbeStep(
            "Slirp interface",
            ("ip", "link", "show", "dev", context.slirp_interface),
        ),
    )
    _require(
        runner,
        context,
        _ProbeStep(
            "Slirp host route",
            ("ip", "route", "get", context.discovery_host),
        ),
    )
    _require(
        runner,
        context,
        _ProbeStep(
            "Slirp masquerade",
            (
                "iptables",
                "-t",
                "nat",
                "-A",
                "POSTROUTING",
                "-s",
                str(CLIENT_NETWORK),
                "-o",
                context.slirp_interface,
                "-j",
                "MASQUERADE",
            ),
        ),
    )


def read_context() -> NamespaceContext:
    raw_host_uid = os.environ.get("TELEPATHY_HOST_UID")
    if raw_host_uid is None:
        raise PreflightError(
            "Linux",
            "launcher identity",
            "TELEPATHY_HOST_UID is missing; invoke run-in-user-namespace.sh",
        )
    try:
        host_uid = int(raw_host_uid)
    except ValueError as error:
        raise PreflightError(
            "Linux",
            "launcher identity",
            f"TELEPATHY_HOST_UID is not an integer: {raw_host_uid!r}",
        ) from error
    discovery_host = os.environ.get(_DISCOVERY_HOST_ENV)
    slirp_interface = os.environ.get(_SLIRP_INTERFACE_ENV)
    if discovery_host is None or slirp_interface is None:
        raise PreflightError(
            "Linux",
            "Slirp discovery bridge",
            f"{_DISCOVERY_HOST_ENV} and {_SLIRP_INTERFACE_ENV} are required",
        )
    return NamespaceContext(
        host_uid=host_uid,
        effective_uid=os.geteuid(),
        uid_map=Path("/proc/self/uid_map").read_text(encoding="utf-8"),
        kernel_release=platform.release(),
        discovery_host=discovery_host,
        slirp_interface=slirp_interface,
    )


def check_required_commands(environment: str) -> None:
    missing = [command for command in _REQUIRED_COMMANDS if shutil.which(command) is None]
    if missing:
        raise PreflightError(
            environment,
            "required commands",
            f"missing from PATH: {', '.join(missing)}; install util-linux, iproute2, and iptables",
        )
