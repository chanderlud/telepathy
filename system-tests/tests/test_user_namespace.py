"""Runs run-in-user-namespace.sh with its namespace runner in a real user namespace.

Only root may create one on a host that blocks them for its users. There these tests run
under run-privileged.sh, and elsewhere as the user.
"""

from __future__ import annotations

import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from collections.abc import Iterator
from pathlib import Path

import pytest

SYSTEM_TEST_ROOT = Path(__file__).resolve().parents[1]
LAUNCHER = SYSTEM_TEST_ROOT / "run-in-user-namespace.sh"
TOPOLOGY_SNAPSHOTS = (
    "namespaces.txt", "links.txt", "addresses.txt", "routes.txt", "forwarding.txt", "qdiscs.txt",
)  # fmt: skip


def _can_map_another_user() -> bool:
    # The root that run-in-user-namespace.sh gives its tests is the only user it maps.
    _, _, users = Path("/proc/self/uid_map").read_text(encoding="utf-8").split()[:3]
    return os.geteuid() == 0 and int(users) > 1


def _user_can_make_namespaces() -> bool:
    if os.geteuid() == 0 or shutil.which("unshare") is None:
        return False
    probe = subprocess.run(["unshare", "--user", "--map-root-user", "true"], capture_output=True)
    return probe.returncode == 0


AS_ROOT = _can_map_another_user()

pytestmark = pytest.mark.skipif(
    not (AS_ROOT or _user_can_make_namespaces()),
    reason="needs user namespaces, or a root that can map another user",
)

# Maps the namespace's root to the owner of the checkout, as unshare does for its caller.
UNSHARE = """#!{python}
import os, sys

uid = {uid}
unshared, unshared_write = os.pipe()
mapped, mapped_write = os.pipe()
if os.fork() == 0:
    os.close(unshared_write)
    os.read(unshared, 1)
    for name in ("uid_map", "gid_map"):
        with open(f"/proc/{{os.getppid()}}/{{name}}", "w") as mapping:
            mapping.write(f"0 {{uid}} 1")
    os.write(mapped_write, b"x")
    os._exit(0)
os.unshare(os.CLONE_NEWUSER | os.CLONE_NEWNET | os.CLONE_NEWNS)
os.write(unshared_write, b"x")
os.read(mapped, 1)
os.wait()
os.setgroups([])
os.setresgid(0, 0, 0)
os.setresuid(0, 0, 0)
command = sys.argv[1:]
while command[0].startswith("--"):
    command.pop(0)
os.execvp(command[0], command)
"""

# Puts the services where the namespace expects them behind Slirp.
SLIRP = """#!/usr/bin/env bash
set -euo pipefail
enter=(nsenter --target "${{@: -2:1}}" {namespaces})
if [[ -n "{interface_name}" ]]; then
  "${{enter[@]}}" ip link add "{interface_name}" type dummy
  "${{enter[@]}}" ip addr add 192.0.2.100/24 dev "{interface_name}"
  "${{enter[@]}}" ip addr add 192.0.2.2/32 dev "{interface_name}"
  "${{enter[@]}}" ip link set "{interface_name}" up
fi
exec "${{enter[@]}}" {python} "{services}"
"""

SERVICES = """
import http.server, os, socket, threading

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def log_message(self, *args):
        pass

for port in (3340, 8080):
    server = http.server.ThreadingHTTPServer(("0.0.0.0", port), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
dns = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
dns.bind(("0.0.0.0", 5300))
os.write(3, b"1")
while True:
    query, sender = dns.recvfrom(512)
    dns.sendto(query[:2] + b"\\x81\\x80" + query[4:], sender)
"""

# Reports the bridge as ready and serves nothing behind it.
NO_SERVICES = """
import os, time

os.write(3, b"1")
while True:
    time.sleep(1)
"""


class Launcher:
    def __init__(
        self, folder: Path, interface: str = "tp-slirp0", services: str = SERVICES
    ) -> None:
        self.folder = folder
        owner = os.environ.get("SUDO_UID") or SYSTEM_TEST_ROOT.stat().st_uid
        self.uid = uid = int(owner) if AS_ROOT else os.getuid()
        commands = folder / "commands"
        commands.mkdir()
        services_file = folder / "services.py"
        services_file.write_text(services, encoding="utf-8")
        stand_ins = {
            "cargo": "#!/bin/sh\n",
            "docker": "#!/bin/sh\n",
            "slirp4netns": SLIRP.format(
                python=sys.executable,
                services=services_file,
                interface_name=interface,
                # A user has rights over the network only inside the user namespace.
                namespaces="--net" if AS_ROOT else "--user --preserve-credentials --net",
            ),
        }
        if AS_ROOT:
            stand_ins["unshare"] = UNSHARE.format(python=sys.executable, uid=uid)
        for name, body in stand_ins.items():
            (commands / name).write_text(body, encoding="utf-8")
            (commands / name).chmod(0o755)
        self.environment = os.environ | {
            "PATH": f"{commands}:{os.environ['PATH']}",
            "HOME": str(folder),
            "TMPDIR": str(folder),
            "SYSTEM_TEST_ARTIFACTS_DIR": str(folder / "artifacts"),
            "SYSTEM_TEST_ORDER_SEED": "seed-ø",
        }
        if AS_ROOT:
            for path in (folder, *folder.rglob("*")):
                os.chown(path, uid, uid)

    def start(self, *command: str) -> subprocess.Popen[str]:
        # The launcher refuses root. The capabilities let its unshare make the namespaces
        # on a host that blocks them for users.
        capabilities = "+sys_admin,+setuid,+setgid"
        as_user = [
            "setpriv",
            f"--reuid={self.uid}",
            f"--regid={self.uid}",
            "--clear-groups",
            f"--inh-caps={capabilities}",
            f"--ambient-caps={capabilities}",
        ]
        return subprocess.Popen(
            [*(as_user if AS_ROOT else []), str(LAUNCHER), *command],
            env=self.environment,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )

    def run(self, *command: str) -> tuple[int, str, str]:
        process = self.start(*command)
        output, errors = process.communicate(timeout=120)
        return process.returncode, output, errors

    @property
    def artifacts(self) -> Path:
        [folder] = (self.folder / "artifacts").glob("run-*")
        return folder

    def manifest(self) -> dict:
        return json.loads((self.artifacts / "manifest.json").read_text(encoding="utf-8"))


@pytest.fixture
def folder() -> Iterator[Path]:
    # pytest's own folders are closed to other users.
    path = Path(tempfile.mkdtemp(prefix="telepathy-launcher-"))
    yield path
    shutil.rmtree(path)


def test_launcher_runs_the_tests_in_a_network_of_their_own(folder: Path) -> None:
    launcher = Launcher(folder)
    report = folder / "report"

    status, _, errors = launcher.run(
        "bash",
        "-c",
        f"""
        {{
          echo "$EUID"
          cat /proc/sys/net/ipv4/ip_forward
          iptables -t nat -S POSTROUTING
          echo "netns: $(ip netns list)"
          echo "links: $(ip -o link show | cut -d: -f2 | tr -d ' ' | paste -sd,)"
          echo "$SYSTEM_TEST_ARTIFACTS_DIR $TELEPATHY_DISCOVERY_LOG_DIR $TELEPATHY_DISCOVERY_HOST"
        }} > {report}
        echo "first warning of the tests" >&2
        ip netns add ns-left-behind
        exit 3
        """,
    )

    assert status == 3, errors
    artifacts = launcher.artifacts
    uid, ip_forward, *nat, namespaces, links, environment = report.read_text().splitlines()
    assert (uid, ip_forward) == ("0", "1")
    assert nat[1:] == ["-A POSTROUTING -s 100.80.0.0/12 -o tp-slirp0 -j MASQUERADE"]
    # The checks before the tests removed what they had created.
    assert namespaces == "netns: "
    assert links == "links: lo,tp-slirp0"
    assert environment == f"{artifacts} {artifacts} 192.0.2.2"

    log = (artifacts / "runner.log").read_bytes()
    assert b"\0" not in log
    assert b"first warning of the tests" in log
    assert b"pytest exit status: 3" in log
    assert "first warning of the tests" in errors
    assert launcher.manifest() == {
        "system_test_order_seed": "seed-ø",
        "pytest_exit_status": 3,
        "relay_url": "http://192.0.2.2:3340",
        "dns_endpoint": "192.0.2.2:5300",
        "ip_forward": "enabled",
    }
    assert all((artifacts / name).is_file() for name in TOPOLOGY_SNAPSHOTS)
    assert "ns-left-behind" in (artifacts / "namespaces.txt").read_text()
    assert "tp-slirp0" in (artifacts / "links.txt").read_text()
    assert "inet 192.0.2.100/24 scope global tp-slirp0" in (artifacts / "addresses.txt").read_text()
    # The local table is part of the routes only when every table is asked for.
    assert "local 192.0.2.2 dev tp-slirp0 table local" in (artifacts / "routes.txt").read_text()
    assert (artifacts / "forwarding.txt").read_text().startswith("-P FORWARD ")
    assert "dev tp-slirp0" in (artifacts / "qdiscs.txt").read_text()
    host_namespaces = subprocess.run(["ip", "netns", "list"], capture_output=True, text=True)
    assert "ns-left-behind" not in host_namespaces.stdout


def test_launcher_without_a_command_only_checks_the_host(folder: Path) -> None:
    launcher = Launcher(folder)

    status, output, errors = launcher.run()

    assert status == 0, errors
    assert output == "namespace preflight passed (native Linux)\n"


def test_launcher_reports_a_missing_bridge_and_runs_no_tests(folder: Path) -> None:
    launcher = Launcher(folder, interface="")
    ran = folder / "ran"

    status, _, errors = launcher.run("touch", str(ran))

    assert status == 2
    assert not ran.exists()
    assert "Slirp interface failed" in errors
    log = (launcher.artifacts / "runner.log").read_text(encoding="utf-8")
    assert "namespace runner failed: unsupported native Linux: Slirp interface failed" in log
    assert f"namespace runner failed; artifacts: {launcher.artifacts}" in log
    assert launcher.manifest()["pytest_exit_status"] is None


def test_launcher_whose_services_do_not_answer_runs_no_tests(folder: Path) -> None:
    """Takes the 30 seconds the runner waits for the services."""
    launcher = Launcher(folder, services=NO_SERVICES)
    ran = folder / "ran"

    status, _, errors = launcher.run("touch", str(ran))

    assert status == 2
    assert not ran.exists()
    assert "discovery readiness timed out after 30" in errors
    assert launcher.manifest()["pytest_exit_status"] is None


def test_terminated_launcher_stops_the_tests_in_the_namespace(folder: Path) -> None:
    launcher = Launcher(folder)
    started = folder / "started"
    process = launcher.start(
        "bash", "-c", f"trap 'echo stopped >> {started}; exit 0' TERM;"
        f"echo $$ > {started}; while true; do sleep 0.1; done",
    )  # fmt: skip
    try:
        deadline = time.monotonic() + 60
        while not started.exists() or not started.read_text():
            assert process.poll() is None, process.communicate()
            assert time.monotonic() < deadline, "the tests never started"
            time.sleep(0.05)
        process.send_signal(signal.SIGTERM)
        _, errors = process.communicate(timeout=60)
    finally:
        process.kill()

    assert process.returncode == 143, errors
    assert started.read_text().splitlines()[1:] == ["stopped"]
    log = (launcher.artifacts / "runner.log").read_text(encoding="utf-8")
    assert "runner interrupted; owned processes stopped" in log
    assert launcher.manifest()["pytest_exit_status"] == 130
