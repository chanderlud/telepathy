"""What a failed test keeps of its network, for somebody who looks at it later."""

from __future__ import annotations

import asyncio
import json
import os
from pathlib import Path

from harness.topology import TopologyManager


def sanitize_nodeid(nodeid: str) -> str:
    safe = []
    for char in nodeid:
        if char.isalnum() or char in ("-", "_", "."):
            safe.append(char)
        else:
            safe.append("_")
    return "".join(safe)


async def capture_dns_server_logs(timeout: float = 5.0) -> str:
    _ = timeout
    log_directory = os.environ.get("TELEPATHY_DISCOVERY_LOG_DIR")
    if log_directory is None:
        return "discovery log directory was not provided by namespace runner"
    log_path = Path(log_directory) / "dns.log"
    if not log_path.is_file():
        return f"discovery DNS log is unavailable: {log_path}"
    return log_path.read_text(encoding="utf-8", errors="replace")


async def capture_live_topology_artifacts(
    topology: TopologyManager, artifact_dir: Path, iteration_id: str
) -> None:
    commands = {
        "namespaces.txt": ("ip", "netns", "list"),
        "links.txt": ("ip", "-details", "link", "show"),
        "addresses.txt": ("ip", "address", "show"),
        "routes.txt": ("ip", "route", "show", "table", "all"),
        "neighbors.txt": ("ip", "neighbor", "show"),
        "forwarding.txt": ("iptables", "-S", "FORWARD"),
        "qdiscs.txt": ("tc", "qdisc", "show"),
        "ip-forward.txt": ("sysctl", "net.ipv4.ip_forward"),
    }
    for namespace in topology.client_namespaces:
        namespace_prefix = ("ip", "netns", "exec", namespace)
        commands.update(
            {
                f"{namespace}-links.txt": namespace_prefix
                + ("ip", "-details", "link", "show"),
                f"{namespace}-addresses.txt": namespace_prefix
                + ("ip", "address", "show"),
                f"{namespace}-routes.txt": namespace_prefix
                + ("ip", "route", "show", "table", "all"),
                f"{namespace}-neighbors.txt": namespace_prefix
                + ("ip", "neighbor", "show"),
                f"{namespace}-qdiscs.txt": namespace_prefix
                + ("tc", "qdisc", "show"),
            }
        )
    for name, command in commands.items():
        command_text = " ".join(command)
        try:
            process = await asyncio.create_subprocess_exec(
                *command,
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE,
            )
            stdout, stderr = await process.communicate()
            payload = (
                f"$ {command_text}\n"
                f"return code: {process.returncode}\n"
                f"--- stdout ---\n{stdout.decode('utf-8', errors='replace')}\n"
                f"--- stderr ---\n{stderr.decode('utf-8', errors='replace')}\n"
            )
        except OSError as error:
            payload = f"$ {command_text}\nsnapshot failed: {error}\n"
        (artifact_dir / name).write_text(payload, encoding="utf-8")
    (artifact_dir / "topology-context.json").write_text(
        json.dumps(
            {
                "worker": os.environ.get("PYTEST_XDIST_WORKER", "0"),
                "iteration": iteration_id,
                "namespaces": topology.client_namespaces,
            },
            indent=2,
        ),
        encoding="utf-8",
    )
