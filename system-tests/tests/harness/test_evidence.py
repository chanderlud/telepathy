"""What is kept of a network that did not come up."""

from __future__ import annotations

import asyncio
import json
from inspect import unwrap
from pathlib import Path

import pytest

from harness.evidence import capture_live_topology_artifacts
from harness.topology import NetworkProfile, TopologyManager
from tests import conftest as fixtures


@pytest.mark.asyncio
async def test_given_live_topology_when_snapshot_commands_fail_then_bundle_is_complete(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    class SnapshotProcess:
        def __init__(
            self, command: tuple[str, ...], returncode: int = 0
        ) -> None:
            self.command = command
            self.returncode = returncode

        async def communicate(self) -> tuple[bytes, bytes]:
            stdout = f"stdout for {' '.join(self.command)}".encode()
            stderr = b"iptables snapshot failed" if self.returncode else b""
            return stdout, stderr

    async def create_snapshot_process(*command: str, **kwargs) -> SnapshotProcess:
        _ = kwargs
        if command == ("tc", "qdisc", "show"):
            raise FileNotFoundError("tc snapshot unavailable")
        return SnapshotProcess(command, returncode=4 if command[0] == "iptables" else 0)

    topology = TopologyManager(worker_id="gw3")
    topology.client_namespaces = ["ns-gw3-cli-0", "ns-gw3-cli-1"]
    monkeypatch.setenv("PYTEST_XDIST_WORKER", "gw3")
    monkeypatch.setattr(asyncio, "create_subprocess_exec", create_snapshot_process)

    await capture_live_topology_artifacts(topology, tmp_path, "iteration-7")

    expected_files = {
        "namespaces.txt",
        "links.txt",
        "addresses.txt",
        "routes.txt",
        "neighbors.txt",
        "forwarding.txt",
        "qdiscs.txt",
        "ip-forward.txt",
        "ns-gw3-cli-0-links.txt",
        "ns-gw3-cli-0-addresses.txt",
        "ns-gw3-cli-0-routes.txt",
        "ns-gw3-cli-0-neighbors.txt",
        "ns-gw3-cli-0-qdiscs.txt",
        "ns-gw3-cli-1-links.txt",
        "ns-gw3-cli-1-addresses.txt",
        "ns-gw3-cli-1-routes.txt",
        "ns-gw3-cli-1-neighbors.txt",
        "ns-gw3-cli-1-qdiscs.txt",
        "topology-context.json",
    }
    assert expected_files <= {path.name for path in tmp_path.iterdir()}
    assert all((tmp_path / name).read_text(encoding="utf-8") for name in expected_files)
    assert "return code: 4" in (tmp_path / "forwarding.txt").read_text()
    assert "iptables snapshot failed" in (tmp_path / "forwarding.txt").read_text()
    assert "tc snapshot unavailable" in (tmp_path / "qdiscs.txt").read_text()
    assert json.loads((tmp_path / "topology-context.json").read_text()) == {
        "worker": "gw3",
        "iteration": "iteration-7",
        "namespaces": ["ns-gw3-cli-0", "ns-gw3-cli-1"],
    }


@pytest.mark.asyncio
async def test_given_setup_failure_when_fixture_exits_then_capture_precedes_single_cleanup(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    events: list[str] = []

    class FailingTopology:
        def __init__(self, worker_id: str) -> None:
            self.worker_id = worker_id
            self.client_namespaces = ["ns-gw4-cli-0", "ns-gw4-cli-1"]

        async def setup(self, num_clients: int, profile: NetworkProfile) -> None:
            _ = num_clients, profile
            raise RuntimeError(
                "command failed: forwarding ping\n"
                "stdout: ping probe output\n"
                "stderr: ping probe failure"
            )

        async def teardown(self) -> None:
            events.append("teardown")
            self.client_namespaces = []

    class Config:
        def getoption(self, name: str) -> str:
            assert name == "artifacts_dir"
            return str(tmp_path)

    class Node:
        nodeid = "tests/calls/test_prompts.py::forwarding-probe"
        rep_call = None

    class Request:
        config = Config()
        node = Node()

    async def capture(
        manager: FailingTopology, artifact_dir: Path, iteration_id: str
    ) -> None:
        assert manager.client_namespaces == ["ns-gw4-cli-0", "ns-gw4-cli-1"]
        assert iteration_id == "iteration-9"
        assert "stdout: ping probe output" in (
            artifact_dir / "setup-error.txt"
        ).read_text()
        assert "stderr: ping probe failure" in (
            artifact_dir / "setup-error.txt"
        ).read_text()
        events.append("capture")

    monkeypatch.setattr(fixtures, "TopologyManager", FailingTopology)
    monkeypatch.setattr(fixtures, "capture_live_topology_artifacts", capture)
    fixture = unwrap(fixtures.topology)(
        NetworkProfile("clean", 0, 0, 0, False, 0),
        "gw4",
        Request(),
        "iteration-9",
    )

    with pytest.raises(RuntimeError, match="forwarding ping"):
        await fixture.__anext__()

    assert events == ["capture", "teardown"]
    cleanup_files = list(tmp_path.glob("*/cleanup.json"))
    assert len(cleanup_files) == 1
    assert json.loads(cleanup_files[0].read_text()) == {
        "topology_teardown": "completed"
    }
