from __future__ import annotations

import asyncio
import base64
import json
import os
import re
import sys
import urllib.error
import urllib.request
import uuid
from collections.abc import AsyncIterator
from contextlib import suppress
from dataclasses import dataclass
from datetime import datetime
from inspect import unwrap
from pathlib import Path

import pytest
import pytest_asyncio
import zbase32
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from harness.process import CliProcess, start_all, terminate_all
from harness.scenario import ScenarioRunner
from harness.topology import NetworkProfile, TopologyManager


SCENARIOS_ROOT = Path(__file__).resolve().parents[1] / "scenarios"


@dataclass(frozen=True)
class Identity:
    secret_key_b64: str
    peer_id_hex: str


@dataclass(frozen=True)
class RoomCliGroup:
    actors: dict[str, CliProcess]
    topology: TopologyManager

NETWORK_PROFILES = [
    NetworkProfile(
        name="clean",
        delay_ms=0,
        jitter_ms=0,
        loss_pct=0.0,
        burst_loss=False,
        seed=100,
    ),
    NetworkProfile(
        name="wan",
        delay_ms=80,
        jitter_ms=20,
        loss_pct=0.2,
        burst_loss=False,
        seed=101,
    ),
    NetworkProfile(
        name="bad_mobile",
        delay_ms=250,
        jitter_ms=100,
        loss_pct=3.0,
        burst_loss=True,
        seed=102,
    ),
    NetworkProfile(
        name="satellite",
        delay_ms=350,
        jitter_ms=150,
        loss_pct=8.0,
        burst_loss=True,
        seed=103,
    ),
]

REPEATED_CALL_PROFILE = NetworkProfile(
    name="repeated_call_moderate_delay_zero_loss",
    delay_ms=300,
    jitter_ms=0,
    loss_pct=0.0,
    burst_loss=False,
    seed=104,
)

ROOM_THREE_ACTORS = ["alice", "bob", "carol"]
ROOM_FOUR_ACTORS = ["alice", "bob", "carol", "dave"]
ROOM_TWENTY_ACTORS = [f"peer{index:02d}" for index in range(1, 21)]
FULL_LOSS_SAMPLES_PER_STAT = 4_800
MAX_CONSECUTIVE_FULL_LOSS_STATS = 20


def _generate_identity() -> Identity:
    private_key = Ed25519PrivateKey.generate()
    secret_key = private_key.private_bytes(
        encoding=serialization.Encoding.Raw,
        format=serialization.PrivateFormat.Raw,
        encryption_algorithm=serialization.NoEncryption(),
    )
    public_key = private_key.public_key().public_bytes(
        encoding=serialization.Encoding.Raw,
        format=serialization.PublicFormat.Raw,
    )
    return Identity(
        secret_key_b64=base64.b64encode(secret_key).decode("ascii"),
        peer_id_hex=public_key.hex(),
    )


async def _set_identity(actor: CliProcess, identity: Identity) -> str:
    response = await actor.send(
        {
            "cmd": "set_identity",
            "args": {"key_b64": identity.secret_key_b64},
        }
    )
    if not response.get("ok"):
        raise AssertionError(f"set_identity failed: {response}")
    return identity.peer_id_hex


async def _set_identity_on_actor(actor: CliProcess, identity: Identity) -> str:
    peer_id = await _set_identity(actor, identity)
    actor.identity = identity
    actor.identity_peer_id = peer_id
    return peer_id


_MANAGER_STATES = ("Stopped", "Starting", "Active", "Failed")


def _manager_state_from_event(message: dict) -> str | None:
    if message.get("kind") != "event" or message.get("type") != "manager_active":
        return None

    matched = [state for state in _MANAGER_STATES if state in message]
    if len(matched) != 1:
        return None
    return matched[0]


def _peer_id_to_z32(peer_id_hex: str) -> str:
    encode = getattr(zbase32, "encode")
    return encode(bytes.fromhex(peer_id_hex))


def _pkarr_record_url(relay_base: str, peer_id_hex: str) -> str:
    z32_key = _peer_id_to_z32(peer_id_hex)
    return f"{relay_base.rstrip('/')}/{z32_key}"


async def _fetch_http_status(url: str) -> int | None:
    def _fetch() -> int | None:
        try:
            with urllib.request.urlopen(url, timeout=2) as response:
                return response.status
        except urllib.error.HTTPError as error:
            return error.code
        except urllib.error.URLError:
            return None

    return await asyncio.to_thread(_fetch)


async def wait_for_pkarr_published(
    peers: list[tuple[CliProcess, str]],
    topology: TopologyManager,
    timeout: float = 15.0,
) -> None:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout

    pending: dict[str, tuple[str, str]] = {}
    for actor, namespace in peers:
        peer_id = actor.identity_peer_id
        if not isinstance(peer_id, str):
            raise AssertionError("cli process missing identity_peer_id before pkarr wait")
        relay_base = topology.pkarr_relay(namespace)
        url = _pkarr_record_url(relay_base, peer_id)
        pending[url] = (namespace, peer_id)

    while loop.time() < deadline and pending:
        for url in list(pending.keys()):
            status = await _fetch_http_status(url)
            if status == 200:
                del pending[url]
        if pending:
            await asyncio.sleep(0.5)

    if not pending:
        return

    details = "\n".join(
        f"  namespace={namespace} peer_id={peer_id} url={url}"
        for url, (namespace, peer_id) in pending.items()
    )
    raise AssertionError(
        f"pkarr records not published within {timeout}s timeout:\n{details}"
    )


def _sanitize_nodeid(nodeid: str) -> str:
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
        nodeid = "tests/test_scenarios.py::forwarding-probe"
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

    module = sys.modules[__name__]
    monkeypatch.setattr(module, "TopologyManager", FailingTopology)
    monkeypatch.setattr(module, "capture_live_topology_artifacts", capture)
    fixture = unwrap(topology)(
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


async def wait_for_relay_ready(actor: CliProcess, timeout: float = 30.0) -> dict:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout
    while loop.time() < deadline:
        for message in actor.stdout_lines():
            if _manager_state_from_event(message) == "Active":
                return message
        await asyncio.sleep(0.05)

    transcript = "\n".join(str(message) for message in actor.stdout_lines())
    stderr = "\n".join(actor.stderr_lines())
    raise AssertionError(
        "manager_active Active event not observed within timeout.\n"
        f"Captured stdout transcript:\n{transcript}\n"
        f"Captured stderr:\n{stderr}"
    )


def _status_name(status: object) -> str | None:
    if isinstance(status, str):
        return status
    if isinstance(status, dict) and len(status) == 1:
        only_key = next(iter(status.keys()))
        if isinstance(only_key, str):
            return only_key
    return None


def _room_peer_from_state(message: dict, state_name: str) -> str | None:
    if message.get("kind") != "event" or message.get("type") != "call_state":
        return None
    state = message.get("state")
    if isinstance(state, dict) and state.get(state_name) is not None:
        peer = state.get(state_name)
        if isinstance(peer, str):
            return peer
    return None


def _latest_session_statuses(messages: list[dict]) -> dict[str, str]:
    statuses: dict[str, str] = {}
    for message in messages:
        if message.get("kind") != "event" or message.get("type") != "session_status":
            continue
        peer = message.get("peer")
        if not isinstance(peer, str):
            continue
        status_name = _status_name(message.get("status"))
        if status_name:
            statuses[peer] = status_name
    return statuses


def _settled_room_members(messages: list[dict]) -> set[str]:
    members: set[str] = set()
    for message in messages:
        joined = _room_peer_from_state(message, "RoomJoin")
        if joined is not None:
            members.add(joined)
            continue
        left = _room_peer_from_state(message, "RoomLeave")
        if left is not None:
            members.discard(left)
    return members


def _error_events(messages: list[dict]) -> list[dict]:
    return [
        message
        for message in messages
        if message.get("kind") == "event" and message.get("type") in {"error", "Error"}
    ]


def _room_mesh_missing(actors: dict[str, CliProcess]) -> list[str]:
    peer_ids = {
        name: actor.identity_peer_id
        for name, actor in actors.items()
        if isinstance(actor.identity_peer_id, str)
    }
    missing: list[str] = []

    for name, actor in actors.items():
        own_peer_id = peer_ids.get(name)
        if own_peer_id is None:
            missing.append(f"{name}: missing identity_peer_id")
            continue

        expected_peers = {peer_id for peer_id in peer_ids.values() if peer_id != own_peer_id}
        messages = actor.stdout_lines()
        if errors := _error_events(messages):
            missing.append(f"{name}: emitted error events {errors}")

        statuses = _latest_session_statuses(messages)
        connected = {
            peer_id
            for peer_id, status in statuses.items()
            if peer_id in expected_peers and status == "Connected"
        }
        if connected != expected_peers:
            missing.append(
                f"{name}: connected peers missing {sorted(expected_peers - connected)}; "
                f"unexpected statuses {statuses}"
            )

        room_members = _settled_room_members(messages)
        if room_members != expected_peers:
            missing.append(
                f"{name}: settled room members expected {sorted(expected_peers)} "
                f"got {sorted(room_members)}"
            )

    return missing


async def wait_for_room_mesh_connected(
    actors: dict[str, CliProcess],
    *,
    timeout: float = 120.0,
    stability_window: float = 2.0,
) -> None:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout
    last_missing: list[str] = []

    while loop.time() < deadline:
        last_missing = _room_mesh_missing(actors)
        if not last_missing:
            await asyncio.sleep(stability_window)
            settled_missing = _room_mesh_missing(actors)
            if not settled_missing:
                return
            last_missing = settled_missing
        await asyncio.sleep(0.2)

    diagnostics = "\n".join(last_missing) if last_missing else "no diagnostics captured"
    raise AssertionError(f"room mesh did not settle within {timeout:.1f}s:\n{diagnostics}")


def _cli_group(
    *,
    topology: TopologyManager,
    binaries: dict[str, str],
    actor_names: list[str],
) -> dict[str, CliProcess]:
    return {
        actor_name: CliProcess(
            binary_path=binaries["cli"],
            namespace=namespace,
            listen_port=0,
            bind_addresses=["0.0.0.0"],
            relay_url=topology.relay_url(namespace),
            dns_endpoint=topology.dns_endpoint(namespace),
            dns_origin_domain=topology.dns_origin_domain(namespace),
            pkarr_relay=topology.pkarr_relay(namespace),
        )
        for actor_name, namespace in zip(actor_names, topology.client_namespaces)
    }


async def _start_cli_group(actors: dict[str, CliProcess], topology: TopologyManager) -> None:
    """Starts the group and brings every actor online. The caller owns the
    actors and stops them whether or not this succeeds."""
    await start_all(actors.values())
    await asyncio.gather(
        *(_set_identity_on_actor(actor, _generate_identity()) for actor in actors.values())
    )
    start_manager_responses = await asyncio.gather(
        *(actor.send({"cmd": "start_manager", "args": {}}) for actor in actors.values())
    )
    for actor_name, response in zip(actors, start_manager_responses):
        assert response.get("ok") is True, f"{actor_name} start_manager failed: {response}"

    await asyncio.gather(*(wait_for_relay_ready(actor) for actor in actors.values()))
    await wait_for_pkarr_published(
        [(actor, actor.namespace) for actor in actors.values()],
        topology,
        timeout=30.0,
    )


async def _terminate_actors(actors: dict[str, CliProcess]) -> None:
    await terminate_all(actors.values())


async def _add_contact(owner: CliProcess, contact_id: str, peer_id: str) -> None:
    response = await owner.send(
        {
            "cmd": "add_contact",
            "args": {"contact_id": contact_id, "peer_id": peer_id},
        }
    )
    assert response.get("ok") is True, f"add_contact {contact_id} failed: {response}"


async def _add_all_contacts(actors: dict[str, CliProcess]) -> None:
    tasks = []
    for owner_name, owner in actors.items():
        for contact_name, contact in actors.items():
            if contact_name == owner_name:
                continue
            peer_id = contact.identity_peer_id
            if not isinstance(peer_id, str):
                raise AssertionError(f"{contact_name} missing identity_peer_id")
            tasks.append(_add_contact(owner, contact_name, peer_id))
    await asyncio.gather(*tasks)


async def _add_sparse_room_contacts(actors: dict[str, CliProcess]) -> None:
    actor_items = list(actors.items())
    tasks = []
    for index, (owner_name, owner) in enumerate(actor_items[:10]):
        contact_names = {
            actor_items[(index + 1) % len(actor_items)][0],
            actor_items[(index + 5) % len(actor_items)][0],
        }
        for contact_name in contact_names:
            contact = actors[contact_name]
            peer_id = contact.identity_peer_id
            if not isinstance(peer_id, str):
                raise AssertionError(f"{contact_name} missing identity_peer_id")
            tasks.append(_add_contact(owner, contact_name, peer_id))
    await asyncio.gather(*tasks)


async def _join_room_from_all(actors: dict[str, CliProcess], *, timeout: float = 60.0) -> None:
    members = _room_member_peer_ids(actors)

    responses = await asyncio.gather(
        *(
            asyncio.wait_for(
                actor.send({"cmd": "join_room", "args": {"members": members}}),
                timeout=timeout,
            )
            for actor in actors.values()
        )
    )
    for actor_name, response in zip(actors, responses):
        assert response.get("ok") is True, f"{actor_name} join_room failed: {response}"


def _room_member_peer_ids(actors: dict[str, CliProcess]) -> list[str]:
    members = sorted(
        peer_id
        for actor in actors.values()
        if isinstance((peer_id := actor.identity_peer_id), str)
    )
    if len(members) != len(actors):
        raise AssertionError("cannot build room members before all actors have identities")
    return members


async def _join_room_from_actor(
    actor_name: str,
    actor: CliProcess,
    members: list[str],
    *,
    timeout: float = 60.0,
) -> dict:
    response = await asyncio.wait_for(
        actor.send({"cmd": "join_room", "args": {"members": members}}),
        timeout=timeout,
    )
    assert response.get("ok") is True, f"{actor_name} join_room failed: {response}"
    return response


def _assert_ack_error_contains(response: dict, expected: str) -> None:
    assert response.get("ok") is False, f"expected failed ack, got {response}"
    error = response.get("error")
    assert isinstance(error, str), f"expected string error in {response}"
    assert expected in error, f"expected {expected!r} in error {error!r}"


def _has_error_event(messages: list[dict]) -> bool:
    for message in messages:
        if message.get("kind") != "event":
            continue
        if message.get("type") in {"Error", "error"}:
            return True
    return False


def _call_state_name(state: object) -> str | None:
    if isinstance(state, str):
        return state
    if isinstance(state, dict) and len(state) == 1:
        only_key = next(iter(state.keys()))
        if isinstance(only_key, str):
            return only_key
    return None


def _is_call_state(event: dict, state_name: str) -> bool:
    if event.get("type") != "call_state":
        return False
    return _call_state_name(event.get("state")) == state_name


def _statistics_since(actor: CliProcess, start_index: int) -> list[dict]:
    return [
        message
        for message in actor.stdout_lines()[start_index:]
        if message.get("kind") == "event" and message.get("type") == "statistics"
    ]


def _max_stat_value(stats: list[dict], field: str) -> float:
    values = [
        value
        for stat in stats
        if isinstance((value := stat.get(field)), (int, float))
    ]
    return float(max(values, default=0.0))


def _longest_full_loss_run(stats: list[dict]) -> int:
    longest = 0
    current = 0
    for stat in stats:
        loss = stat.get("loss")
        if isinstance(loss, int) and loss >= FULL_LOSS_SAMPLES_PER_STAT:
            current += 1
            longest = max(longest, current)
        else:
            current = 0
    return longest


def _has_sustained_full_loss_then_recovery(stats: list[dict]) -> bool:
    current = 0
    for stat in stats:
        loss = stat.get("loss")
        if isinstance(loss, int) and loss >= FULL_LOSS_SAMPLES_PER_STAT:
            current += 1
            continue
        if current >= MAX_CONSECUTIVE_FULL_LOSS_STATS:
            return True
        current = 0
    return False


async def _accept_next_call(callee: CliProcess, contact_id: str) -> None:
    prompt = await callee.expect_event(
        lambda event: event.get("type") == "accept_call_prompt"
        and event.get("contact_id") == contact_id,
        timeout=20.0,
    )
    request_id = prompt.get("request_id")
    assert isinstance(request_id, str), f"accept_call_prompt missing request_id: {prompt}"
    response = await callee.send(
        {"cmd": "accept_call", "args": {"request_id": request_id, "accept": True}}
    )
    assert response.get("ok") is True, f"accept_call failed: {response}"


async def _start_call_and_wait_connected(
    caller: CliProcess,
    callee: CliProcess,
    *,
    caller_contact_id: str,
    callee_contact_id: str,
) -> None:
    response = await caller.send(
        {"cmd": "start_call", "args": {"contact_id": caller_contact_id}}
    )
    assert response.get("ok") is True, f"start_call failed: {response}"
    await _accept_next_call(callee, callee_contact_id)
    await asyncio.gather(
        caller.expect_event(lambda event: _is_call_state(event, "Connected"), timeout=20.0),
        callee.expect_event(lambda event: _is_call_state(event, "Connected"), timeout=20.0),
    )


async def _collect_statistics_window(
    actor: CliProcess,
    *,
    duration: float,
) -> list[dict]:
    start_index = len(actor.stdout_lines())
    await asyncio.sleep(duration)
    return _statistics_since(actor, start_index)


def _assert_no_sustained_full_loss(actor_name: str, stats: list[dict]) -> None:
    longest_run = _longest_full_loss_run(stats)
    max_loss = _max_stat_value(stats, "loss")
    max_download = _max_stat_value(stats, "download_bandwidth")

    assert not _has_sustained_full_loss_then_recovery(stats), (
        f"{actor_name} recorded issue #44 sustained full-loss then recovery; "
        f"longest_run={longest_run}, "
        f"max_loss={max_loss}, max_download_bandwidth={max_download}, stats={stats}"
    )


async def _room_cli_group_fixture(
    *,
    profile: NetworkProfile,
    worker_tag: str,
    binaries: dict[str, str],
    actor_names: list[str],
) -> AsyncIterator[RoomCliGroup]:
    topology = TopologyManager(worker_id=f"{worker_tag}-room-{len(actor_names)}")
    actors: dict[str, CliProcess] = {}
    try:
        await topology.setup(num_clients=len(actor_names), profile=profile)
        if not topology.client_namespaces:
            pytest.skip(
                "topology setup did not create client namespaces; "
                "network namespace privileges (CAP_NET_ADMIN / ip netns) are required"
            )
        # Assigned before any CLI starts, so a setup step that fails after
        # some CLIs are running still stops them below.
        actors = _cli_group(topology=topology, binaries=binaries, actor_names=actor_names)
        await _start_cli_group(actors, topology)
        yield RoomCliGroup(actors=actors, topology=topology)
    finally:
        try:
            await _terminate_actors(actors)
        finally:
            await topology.teardown()


@pytest_asyncio.fixture
async def topology(
    profile: NetworkProfile,
    worker_tag: str,
    request: pytest.FixtureRequest,
    iteration_id: str,
) -> AsyncIterator[TopologyManager]:
    manager = TopologyManager(worker_id=worker_tag)
    test_failed = False
    setup_failure: str | None = None
    artifact_dir: Path | None = None
    try:
        await manager.setup(num_clients=2, profile=profile)
        if not manager.client_namespaces:
            pytest.skip(
                "topology setup did not create client namespaces; "
                "network namespace privileges (CAP_NET_ADMIN / ip netns) are required"
            )
        yield manager
    except pytest.skip.Exception:
        raise
    # A setup that times out is cancelled, and CancelledError is no Exception.
    except BaseException as error:
        test_failed = True
        setup_failure = f"{type(error).__name__}: {error}"
        raise
    finally:
        call_report = getattr(request.node, "rep_call", None)
        if test_failed or getattr(call_report, "failed", False):
            artifacts_root = Path(str(request.config.getoption("artifacts_dir"))).resolve()
            timestamp = datetime.utcnow().strftime("%Y%m%dT%H%M%SZ")
            artifact_dir = artifacts_root / f"{_sanitize_nodeid(request.node.nodeid)}__{timestamp}"
            artifact_dir.mkdir(parents=True, exist_ok=True)
            artifact_dir.chmod(0o700)
            if setup_failure is not None:
                (artifact_dir / "setup-error.txt").write_text(
                    setup_failure, encoding="utf-8"
                )
            await capture_live_topology_artifacts(manager, artifact_dir, iteration_id)
        cleanup = "completed"
        try:
            await manager.teardown()
        except BaseException as error:
            cleanup = f"failed: {error}"
            raise
        finally:
            if artifact_dir is not None:
                (artifact_dir / "cleanup.json").write_text(
                    json.dumps({"topology_teardown": cleanup}), encoding="utf-8"
                )


@pytest_asyncio.fixture
async def cli_pair(
    topology: TopologyManager,
    binaries: dict[str, str],
    request: pytest.FixtureRequest,
) -> AsyncIterator[dict[str, CliProcess]]:
    alice_namespace = topology.client_namespaces[0]
    bob_namespace = topology.client_namespaces[1]
    capture_audio_frame_indices = (
        request.node.get_closest_marker("capture_audio_frame_indices") is not None
    )

    alice = CliProcess(
        binary_path=binaries["cli"],
        namespace=alice_namespace,
        listen_port=0,
        bind_addresses=["0.0.0.0"],
        relay_url=topology.relay_url(alice_namespace),
        dns_endpoint=topology.dns_endpoint(alice_namespace),
        dns_origin_domain=topology.dns_origin_domain(alice_namespace),
        pkarr_relay=topology.pkarr_relay(alice_namespace),
        capture_audio_frame_indices=capture_audio_frame_indices,
    )
    bob = CliProcess(
        binary_path=binaries["cli"],
        namespace=bob_namespace,
        listen_port=0,
        bind_addresses=["0.0.0.0"],
        relay_url=topology.relay_url(bob_namespace),
        dns_endpoint=topology.dns_endpoint(bob_namespace),
        dns_origin_domain=topology.dns_origin_domain(bob_namespace),
        pkarr_relay=topology.pkarr_relay(bob_namespace),
        capture_audio_frame_indices=capture_audio_frame_indices,
    )
    test_failed = False
    try:
        await alice.start()
        await bob.start()

        await _set_identity_on_actor(alice, _generate_identity())
        await _set_identity_on_actor(bob, _generate_identity())
        alice_manager_start, bob_manager_start = await asyncio.gather(
            alice.send({"cmd": "start_manager", "args": {}}),
            bob.send({"cmd": "start_manager", "args": {}}),
        )
        assert alice_manager_start.get("ok") is True
        assert bob_manager_start.get("ok") is True
        await asyncio.gather(wait_for_relay_ready(alice), wait_for_relay_ready(bob))
        await wait_for_pkarr_published(
            [(alice, alice_namespace), (bob, bob_namespace)],
            topology,
            timeout=15.0,
        )

        yield {"alice": alice, "bob": bob}
    except BaseException:
        test_failed = True
        raise
    finally:
        try:
            if test_failed:
                logs = await capture_dns_server_logs()
                artifacts_root = Path(str(request.config.getoption("artifacts_dir"))).resolve()
                timestamp = datetime.utcnow().strftime("%Y%m%dT%H%M%SZ")
                nodeid = _sanitize_nodeid(request.node.nodeid)
                artifact_dir = artifacts_root / f"{nodeid}__{timestamp}"
                artifact_dir.mkdir(parents=True, exist_ok=True)
                artifact_dir.chmod(0o700)
                (artifact_dir / "dns-server.log").write_text(logs, encoding="utf-8")
                await capture_live_topology_artifacts(topology, artifact_dir, "0")
        finally:
            await terminate_all([bob, alice])


@pytest_asyncio.fixture
async def room_cli_three(
    profile: NetworkProfile,
    worker_tag: str,
    binaries: dict[str, str],
) -> AsyncIterator[RoomCliGroup]:
    async for group in _room_cli_group_fixture(
        profile=profile,
        worker_tag=worker_tag,
        binaries=binaries,
        actor_names=ROOM_THREE_ACTORS,
    ):
        yield group


@pytest_asyncio.fixture
async def room_cli_four(
    profile: NetworkProfile,
    worker_tag: str,
    binaries: dict[str, str],
) -> AsyncIterator[RoomCliGroup]:
    async for group in _room_cli_group_fixture(
        profile=profile,
        worker_tag=worker_tag,
        binaries=binaries,
        actor_names=ROOM_FOUR_ACTORS,
    ):
        yield group


@pytest_asyncio.fixture
async def room_cli_twenty(
    profile: NetworkProfile,
    worker_tag: str,
    binaries: dict[str, str],
) -> AsyncIterator[RoomCliGroup]:
    async for group in _room_cli_group_fixture(
        profile=profile,
        worker_tag=worker_tag,
        binaries=binaries,
        actor_names=ROOM_TWENTY_ACTORS,
    ):
        yield group


async def _run_scenario(name: str, actors: dict[str, CliProcess]) -> None:
    runner = ScenarioRunner()
    scenario = runner.load(SCENARIOS_ROOT / name)
    variables: dict[str, str] = {}
    for actor_name, actor in actors.items():
        peer_id = actor.identity_peer_id
        if isinstance(peer_id, str):
            variables[f"{actor_name}.peer_id"] = peer_id
        identity = actor.identity
        if isinstance(identity, Identity):
            variables[f"{actor_name}.identity_key_b64"] = identity.secret_key_b64
    await runner.run(scenario, actors, initial_variables=variables)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_room_three_all_contacts_full_mesh(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile, room_cli_three.topology
    await _run_scenario("room_three_all_contacts.yaml", room_cli_three.actors)
    await wait_for_room_mesh_connected(room_cli_three.actors, timeout=120.0)


@pytest.mark.asyncio
@pytest.mark.xdist_group(name="room_twenty_partial_contacts_full_mesh")
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_twenty_partial_contacts_full_mesh(
    room_cli_twenty: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile, room_cli_twenty.topology
    await _add_sparse_room_contacts(room_cli_twenty.actors)
    await _join_room_from_all(room_cli_twenty.actors, timeout=90.0)
    await wait_for_room_mesh_connected(
        room_cli_twenty.actors,
        timeout=300.0,
        stability_window=5.0,
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_four_mixed_contacts_full_mesh(
    room_cli_four: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile, room_cli_four.topology
    await _run_scenario("room_four_mixed_contacts.yaml", room_cli_four.actors)
    await wait_for_room_mesh_connected(room_cli_four.actors, timeout=120.0)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_call_timeout_then_room_join_full_mesh(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile, room_cli_three.topology
    await _run_scenario("call_timeout_then_room_join.yaml", room_cli_three.actors)
    await wait_for_room_mesh_connected(room_cli_three.actors, timeout=120.0)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_end_releases_call_slot_for_rejoin(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile, room_cli_three.topology
    actors = room_cli_three.actors
    members = _room_member_peer_ids(actors)

    await _add_all_contacts(actors)
    await _join_room_from_all(actors, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)

    duplicate_response = await actors["alice"].send(
        {"cmd": "join_room", "args": {"members": members}}
    )
    _assert_ack_error_contains(duplicate_response, "A call is already active")

    await asyncio.gather(
        *(actor.send({"cmd": "end_call", "args": {}}) for actor in actors.values())
    )
    await asyncio.sleep(1.0)

    await _join_room_from_all(actors, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_peer_leave_and_rejoin(
    room_cli_four: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile, room_cli_four.topology
    actors = room_cli_four.actors
    members = _room_member_peer_ids(actors)

    await _add_all_contacts(actors)
    await _join_room_from_all(actors, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)

    leaving = actors["carol"]
    leave_response = await leaving.send({"cmd": "end_call", "args": {}})
    assert leave_response.get("ok") is True, f"carol end_call failed: {leave_response}"

    remaining = {name: actor for name, actor in actors.items() if name != "carol"}
    await wait_for_room_mesh_connected(remaining, timeout=120.0)

    await _join_room_from_actor("carol", leaving, members, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)
    assert not _has_error_event(leaving.stdout_lines())


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_member_that_rejoined_while_muted_hears_the_unmute(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """bob leaves and rejoins on one session while alice sends nothing."""
    _ = topology, profile
    alice = cli_pair["alice"]
    bob = cli_pair["bob"]
    bob_peer_id = bob.identity_peer_id
    members = _room_member_peer_ids(cli_pair)
    await _connect_pair_sessions(alice, bob)
    await _send_ok(alice, "alice", {"cmd": "set_muted", "args": {"value": True}})
    await _join_room_from_all(cli_pair)

    async def alice_sees(state: str, since: int) -> None:
        await _wait_for_message_since(
            alice,
            since,
            lambda message: _room_peer_from_state(message, state) == bob_peer_id,
            timeout=30.0,
            description=f"alice {state} of bob",
        )

    await alice_sees("RoomJoin", 0)
    left_at = len(alice.stdout_lines())
    await _send_ok(bob, "bob", {"cmd": "end_call", "args": {}})
    await alice_sees("RoomLeave", left_at)
    await _join_room_from_actor("bob", bob, members)
    await alice_sees("RoomJoin", left_at)

    await _send_ok(alice, "alice", {"cmd": "set_muted", "args": {"value": False}})

    stats = await _collect_statistics_window(bob, duration=4.0)
    assert _max_stat_value(stats, "output_level") > 0.0, f"bob hears nothing: {stats}"

@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_call_prompt_has_the_ringtone_only_for_a_callee_that_plays_custom_ones(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """Three calls, because a callee shows no fourth prompt of a caller that gave up three
    times in a row."""
    _ = topology, profile
    alice = cli_pair["alice"]
    bob = cli_pair["bob"]
    await _connect_pair_sessions(alice, bob)
    sound = SCENARIOS_ROOT.parents[1] / "assets" / "sounds" / "mute.sea"
    ringtone = base64.b64encode(sound.read_bytes()).decode("ascii")

    async def bob_is_shown_a_ringtone() -> bool:
        since = len(bob.stdout_lines())
        await _send_ok(alice, "alice", {"cmd": "start_call", "args": {"contact_id": "bob"}})
        prompt = await _wait_for_message_since(
            bob,
            since,
            lambda message: message.get("type") == "accept_call_prompt",
            timeout=20.0,
            description="bob's prompt",
        )
        await _send_ok(alice, "alice", {"cmd": "end_call", "args": {}})
        await _wait_for_message_since(
            bob,
            since,
            lambda message: message.get("type") == "accept_call_canceled",
            timeout=20.0,
            description="the end of bob's prompt",
        )
        return prompt["has_ringtone"]

    async def alice_sends(data: str | None) -> None:
        await _send_ok(alice, "alice", {"cmd": "set_custom_ringtone", "args": {"data_b64": data}})

    async def bob_plays_custom_ringtones(value: bool) -> None:
        command = {"cmd": "set_play_custom_ringtones", "args": {"value": value}}
        await _send_ok(bob, "bob", command)

    await alice_sends(ringtone)
    await bob_plays_custom_ringtones(True)
    assert await bob_is_shown_a_ringtone() is True
    await bob_plays_custom_ringtones(False)
    assert await bob_is_shown_a_ringtone() is False, "bob has turned custom ringtones off"
    await bob_plays_custom_ringtones(True)
    await alice_sends(None)
    assert await bob_is_shown_a_ringtone() is False, "alice sends none any more"


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_session_stopped_by_one_side_takes_no_call_until_it_is_started_again(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    alice = cli_pair["alice"]
    bob = cli_pair["bob"]
    alice_peer_id = alice.identity_peer_id
    bob_peer_id = bob.identity_peer_id
    await _connect_pair_sessions(alice, bob)

    stopped_at = len(bob.stdout_lines())
    await _send_ok(alice, "alice", {"cmd": "stop_session", "args": {"contact_id": "bob"}})
    await _wait_for_message_since(
        bob,
        stopped_at,
        lambda message: _is_session_status(message, alice_peer_id, "Inactive"),
        timeout=20.0,
        description="bob's session to alice Inactive",
    )
    refused = await alice.send({"cmd": "start_call", "args": {"contact_id": "bob"}})
    _assert_ack_error_contains(refused, "No session found for contact")

    started_at = (len(alice.stdout_lines()), len(bob.stdout_lines()))
    await _send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}})
    await asyncio.gather(
        _wait_for_message_since(
            alice,
            started_at[0],
            lambda message: _is_session_status(message, bob_peer_id, "Connected"),
            timeout=45.0,
            description="alice's session to bob Connected again",
        ),
        _wait_for_message_since(
            bob,
            started_at[1],
            lambda message: _is_session_status(message, alice_peer_id, "Connected"),
            timeout=45.0,
            description="bob's session to alice Connected again",
        ),
    )
    await _send_ok(alice, "alice", {"cmd": "start_call", "args": {"contact_id": "bob"}})
    await _wait_for_message_since(
        bob,
        started_at[1],
        lambda message: message.get("type") == "accept_call_prompt",
        timeout=20.0,
        description="bob's prompt after the new session",
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_call_lines_name_their_call(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """CALL-04: a reader of the CLI can tell which call a line belongs to."""
    _ = topology, profile
    alice = cli_pair["alice"]
    bob = cli_pair["bob"]
    await _connect_pair_sessions(alice, bob)

    call_ids: list[int] = []
    for text in ("Première appel", "Deuxième appel 📞"):
        started_at, _bob_index = await _call_and_wait_connected_since(alice, bob, label=text)
        await _send_ok(
            bob,
            "bob",
            {
                "cmd": "send_chat",
                "args": {"contact_id": "alice", "text": text, "attachments": []},
            },
        )
        received = await _wait_for_message_since(
            alice,
            started_at,
            lambda message: message.get("type") == "message_received",
            timeout=20.0,
            description=f"alice receives {text}",
        )
        await _send_ok(bob, "bob", {"cmd": "end_call", "args": {}})
        await _wait_for_message_since(
            alice,
            started_at,
            lambda message: _is_call_state(message, "CallEnded"),
            timeout=20.0,
            description=f"alice CallEnded of {text}",
        )
        named = {
            message["call_id"]
            for message in alice.stdout_lines()[started_at:]
            if message.get("type") in ("call_state", "message_received")
        }
        assert received["text"] == text
        assert len(named) == 1, f"the lines of one call name {named}"
        call_ids += named

    assert call_ids[0] < call_ids[1], call_ids


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_peer_hard_crash_relaunch_and_rejoin(
    room_cli_four: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile
    actors = room_cli_four.actors

    await _add_all_contacts(actors)
    await _join_room_from_all(actors, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)

    crashed = actors["dave"]
    crashed_identity = getattr(crashed, "identity", None)
    if not isinstance(crashed_identity, Identity):
        raise AssertionError("dave identity missing before crash")

    await crashed.crash()
    remaining = {name: actor for name, actor in actors.items() if name != "dave"}
    await wait_for_room_mesh_connected(remaining, timeout=120.0)

    await crashed.restart()
    await _set_identity_on_actor(crashed, crashed_identity)
    restart_manager_response = await crashed.send({"cmd": "start_manager", "args": {}})
    assert restart_manager_response.get("ok") is True, (
        f"dave start_manager after crash failed: {restart_manager_response}"
    )
    await wait_for_relay_ready(crashed)
    await wait_for_pkarr_published(
        [(crashed, crashed.namespace)],
        room_cli_four.topology,
        timeout=30.0,
    )

    dave_peer_id = crashed.identity_peer_id
    if not isinstance(dave_peer_id, str):
        raise AssertionError("dave missing identity_peer_id after restart")
    await asyncio.gather(
        *(_add_contact(actor, "dave", dave_peer_id) for actor in remaining.values())
    )
    await _add_all_contacts({"dave": crashed, **remaining})

    members = _room_member_peer_ids(actors)
    await _join_room_from_actor("dave", crashed, members, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_smoke_ready(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await _run_scenario("smoke_ready.yaml", cli_pair)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_smoke_session(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await _run_scenario("smoke_session.yaml", cli_pair)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_session_one_sided_contact(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await _run_scenario("session_one_sided_contact.yaml", cli_pair)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_session_simultaneous_dial(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await _run_scenario("session_simultaneous_dial.yaml", cli_pair)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_call_simultaneous_dial(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await _run_scenario("call_simultaneous_dial.yaml", cli_pair)

    alice = cli_pair["alice"]
    bob = cli_pair["bob"]

    alice_lines = alice.stdout_lines()
    bob_lines = bob.stdout_lines()

    def _call_states(messages: list[dict]) -> list[str]:
        states: list[str] = []
        for message in messages:
            if message.get("kind") != "event" or message.get("type") != "call_state":
                continue
            state = message.get("state")
            if isinstance(state, str):
                states.append(state)
            elif isinstance(state, dict) and len(state) == 1:
                only_key = next(iter(state.keys()))
                if isinstance(only_key, str):
                    states.append(only_key)
        return states

    alice_call_states = _call_states(alice_lines)
    bob_call_states = _call_states(bob_lines)
    assert (
        "Connected" in alice_call_states
    ), f"alice did not receive call_state Connected; observed {alice_call_states}"
    assert (
        "Connected" in bob_call_states
    ), f"bob did not receive call_state Connected; observed {bob_call_states}"


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_session_simultaneous_dial_then_call(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await _run_scenario("session_simultaneous_dial_then_call.yaml", cli_pair)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_caller_cancel_during_glare_then_room(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await _run_scenario("caller_cancel_during_glare_then_room.yaml", cli_pair)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_call_prompt_survives_session_restart(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    alice = cli_pair["alice"]
    bob = cli_pair["bob"]
    alice_peer_id = alice.identity_peer_id
    bob_peer_id = bob.identity_peer_id
    assert isinstance(alice_peer_id, str) and isinstance(bob_peer_id, str)

    await _add_contact(alice, "bob", bob_peer_id)
    await _add_contact(bob, "alice", alice_peer_id)
    for owner, peer in ((alice, bob_peer_id), (bob, alice_peer_id)):
        response = await owner.send({"cmd": "start_session", "args": {"contact_id": "bob" if owner is alice else "alice"}})
        assert response.get("ok") is True, f"start_session failed: {response}"
    await asyncio.gather(
        alice.expect_event(
            lambda event: event.get("type") == "session_status"
            and isinstance(event.get("status"), dict)
            and "Connected" in event["status"],
            timeout=45.0,
        ),
        bob.expect_event(
            lambda event: event.get("type") == "session_status"
            and isinstance(event.get("status"), dict)
            and "Connected" in event["status"],
            timeout=45.0,
        ),
    )

    response = await alice.send({"cmd": "start_call", "args": {"contact_id": "bob"}})
    assert response.get("ok") is True, f"start_call failed: {response}"
    original_prompt = await bob.expect_event(
        lambda event: event.get("type") == "accept_call_prompt",
        timeout=60.0,
    )
    original_request_id = original_prompt.get("request_id")
    assert isinstance(original_request_id, str), (
        f"original accept_call_prompt missing request_id: {original_prompt}"
    )

    alice_identity = alice.identity
    assert isinstance(alice_identity, Identity)
    await alice.restart()
    await _set_identity_on_actor(alice, alice_identity)
    restart_manager_response = await alice.send({"cmd": "start_manager", "args": {}})
    assert restart_manager_response.get("ok") is True, (
        f"start_manager after restart failed: {restart_manager_response}"
    )

    # The caller's process is gone, so Bob's original prompt must be cancelled
    # (directly or once the offer window elapses).
    try:
        await bob.expect_event(
            lambda event: event.get("type") == "accept_call_canceled"
            and event.get("request_id") == original_request_id,
            timeout=30.0,
        )
    except Exception as exc:
        raise AssertionError(
            "original prompt not cancelled after caller restart; "
            f"bob stdout tail: {bob.stdout_lines()[-30:]}; "
            f"bob stderr tail: {bob.stderr_lines()[-15:]}"
        ) from exc

    await _add_contact(alice, "bob", bob_peer_id)
    # Churn can drop a fresh session between its Connected emission and the
    # start_call lookup; retry the pair until the call lands.
    for _ in range(4):
        response = await alice.send({"cmd": "start_session", "args": {"contact_id": "bob"}})
        assert response.get("ok") is True, f"start_session after restart failed: {response}"
        await alice.expect_event(
            lambda event: event.get("type") == "session_status"
            and isinstance(event.get("status"), dict)
            and "Connected" in event["status"],
            timeout=45.0,
        )
        response = await alice.send({"cmd": "start_call", "args": {"contact_id": "bob"}})
        if response.get("ok") is True:
            break
    else:
        raise AssertionError("start_call after restart never landed on a live session")

    # Churn can cancel a prompt before the accept lands, so accept the first one that is
    # still open and call again if Alice's negotiation has ended.
    last_error: Exception | None = None
    for _ in range(4):
        try:
            prompt = await bob.expect_event(
                lambda event: event.get("type") == "accept_call_prompt"
                and isinstance(event.get("request_id"), str)
                and event.get("request_id") != original_request_id,
                timeout=45.0,
            )
        except Exception as exc:
            last_error = exc
            response = await alice.send(
                {"cmd": "start_session", "args": {"contact_id": "bob"}}
            )
            if response.get("ok") is not True:
                last_error = AssertionError(
                    f"retry start_session failed: {response}"
                )
                continue
            response = await alice.send(
                {"cmd": "start_call", "args": {"contact_id": "bob"}}
            )
            if response.get("ok") is not True:
                last_error = AssertionError(f"retry start_call failed: {response}")
            continue
        accept_response = await bob.send(
            {
                "cmd": "accept_call",
                "args": {"request_id": prompt.get("request_id"), "accept": True},
            }
        )
        if accept_response.get("ok") is True:
            break
        last_error = AssertionError(f"accept_call failed: {accept_response}")
    else:
        raise AssertionError(
            f"no accept_call succeeded across raised prompts: {last_error}; "
            f"bob stdout tail: {bob.stdout_lines()[-30:]}; "
            f"bob stderr tail: {bob.stderr_lines()[-30:]}; "
            f"alice stdout tail: {alice.stdout_lines()[-15:]}"
        )

    await asyncio.gather(
        alice.expect_event(lambda event: _is_call_state(event, "Connected"), timeout=20.0),
        bob.expect_event(lambda event: _is_call_state(event, "Connected"), timeout=20.0),
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_call_prompt_survives_hard_session_restart(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    alice = cli_pair["alice"]
    bob = cli_pair["bob"]
    alice_peer_id = alice.identity_peer_id
    bob_peer_id = bob.identity_peer_id
    assert isinstance(alice_peer_id, str) and isinstance(bob_peer_id, str)

    await _add_contact(alice, "bob", bob_peer_id)
    await _add_contact(bob, "alice", alice_peer_id)
    await asyncio.gather(
        alice.send({"cmd": "start_session", "args": {"contact_id": "bob"}}),
        bob.send({"cmd": "start_session", "args": {"contact_id": "alice"}}),
    )
    await asyncio.gather(
        alice.expect_event(
            lambda event: event.get("type") == "session_status"
            and isinstance(event.get("status"), dict)
            and "Connected" in event["status"],
            timeout=45.0,
        ),
        bob.expect_event(
            lambda event: event.get("type") == "session_status"
            and isinstance(event.get("status"), dict)
            and "Connected" in event["status"],
            timeout=45.0,
        ),
    )

    response = await alice.send({"cmd": "start_call", "args": {"contact_id": "bob"}})
    assert response.get("ok") is True, f"start_call failed: {response}"
    original_prompt = await bob.expect_event(
        lambda event: event.get("type") == "accept_call_prompt",
        timeout=60.0,
    )
    original_request_id = original_prompt.get("request_id")
    alice_identity = alice.identity
    assert isinstance(alice_identity, Identity)

    await alice.crash()
    await alice.restart()
    await _set_identity_on_actor(alice, alice_identity)
    restart_manager_response = await alice.send({"cmd": "start_manager", "args": {}})
    assert restart_manager_response.get("ok") is True, (
        f"start_manager after crash failed: {restart_manager_response}"
    )

    await bob.expect_event(
        lambda event: event.get("type") == "accept_call_canceled"
        and event.get("request_id") == original_request_id,
        timeout=30.0,
    )
    await _add_contact(alice, "bob", bob_peer_id)
    response = await alice.send({"cmd": "start_session", "args": {"contact_id": "bob"}})
    assert response.get("ok") is True, f"start_session after crash failed: {response}"

    terminal_status = await alice.expect_event(
        lambda event: event.get("type") == "session_status"
        and (
            event.get("status") == "Inactive"
            or (
                isinstance(event.get("status"), dict)
                and "Connected" in event["status"]
            )
        ),
        timeout=45.0,
    )
    assert isinstance(terminal_status.get("status"), dict) and "Connected" in terminal_status["status"], (
        "restarted Alice became inactive after Bob retained its stale predecessor"
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_call_hello_ack_timeout(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await _run_scenario("call_hello_ack_timeout.yaml", cli_pair)

    alice = cli_pair["alice"]
    alice_lines = alice.stdout_lines()

    def _call_states(messages: list[dict]) -> list[str]:
        states: list[str] = []
        for message in messages:
            if message.get("kind") != "event" or message.get("type") != "call_state":
                continue
            state = message.get("state")
            if isinstance(state, str):
                states.append(state)
            elif isinstance(state, dict) and len(state) == 1:
                only_key = next(iter(state.keys()))
                if isinstance(only_key, str):
                    states.append(only_key)
        return states

    alice_call_states = _call_states(alice_lines)
    assert (
        "CallEnded" in alice_call_states
    ), f"alice did not receive call_state CallEnded; observed {alice_call_states}"


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "profile", [REPEATED_CALL_PROFILE], ids=lambda profile: profile.name
)
async def test_call_repeated_without_restart_keeps_remote_audio(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await _run_scenario("call_repeated_without_restart.yaml", cli_pair)

    alice = cli_pair["alice"]
    bob = cli_pair["bob"]

    await _start_call_and_wait_connected(
        alice,
        bob,
        caller_contact_id="bob",
        callee_contact_id="alice",
    )

    first_call_bob_stats = await _collect_statistics_window(bob, duration=3.0)
    _assert_no_sustained_full_loss("bob during first call", first_call_bob_stats)

    # The bounded datagram queue needs enough stale frames to keep bob dark past the 2 s
    # threshold during the second call's handshake.
    await asyncio.sleep(5.0)

    end_response = await bob.send({"cmd": "end_call", "args": {}})
    assert end_response.get("ok") is True, f"bob end_call failed: {end_response}"

    # The second call must start soon after the first one ends.
    await asyncio.sleep(0.5)

    await _start_call_and_wait_connected(
        alice,
        bob,
        caller_contact_id="bob",
        callee_contact_id="alice",
    )

    second_call_bob_stats = await _collect_statistics_window(bob, duration=4.0)
    _assert_no_sustained_full_loss("bob during second call", second_call_bob_stats)
    max_second_call_output = _max_stat_value(second_call_bob_stats, "output_level")
    assert max_second_call_output > 0.0, (
        "bob did not observe nonzero output_level during second call; "
        f"max_output_level={max_second_call_output}, stats={second_call_bob_stats}"
    )


@pytest.mark.asyncio
@pytest.mark.capture_audio_frame_indices
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_call_drain_audio_frame_indices_strictly_increasing(
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    alice = cli_pair["alice"]
    bob = cli_pair["bob"]

    alice_peer_id = alice.identity_peer_id
    bob_peer_id = bob.identity_peer_id
    if not isinstance(alice_peer_id, str) or not isinstance(bob_peer_id, str):
        raise AssertionError("missing CLI identity peer ID")
    await asyncio.gather(
        _add_contact(alice, "bob", bob_peer_id),
        _add_contact(bob, "alice", alice_peer_id),
    )

    start_responses = await asyncio.gather(
        alice.send({"cmd": "start_session", "args": {"contact_id": "bob"}}),
        bob.send({"cmd": "start_session", "args": {"contact_id": "alice"}}),
    )
    assert all(response.get("ok") is True for response in start_responses)
    await asyncio.gather(
        alice.expect_event(
            lambda event: event.get("type") == "session_status"
            and _status_name(event.get("status")) == "Connected",
            timeout=20.0,
        ),
        bob.expect_event(
            lambda event: event.get("type") == "session_status"
            and _status_name(event.get("status")) == "Connected",
            timeout=20.0,
        ),
    )

    await _start_call_and_wait_connected(
        alice,
        bob,
        caller_contact_id="bob",
        callee_contact_id="alice",
    )

    await asyncio.sleep(3.0)

    response = await bob.send({"cmd": "drain_audio_frame_indices", "args": {}})
    data = response.get("data")
    indices = data.get("indices") if isinstance(data, dict) else None
    assert response.get("kind") == "result", (
        f"profile={profile.name}, observed_indices={indices}, response={response}"
    )

    assert isinstance(indices, list), (
        f"profile={profile.name} drain_audio_frame_indices returned non-list indices: {response}"
    )
    assert 1 < len(indices) <= 512, (
        f"profile={profile.name}, observed_indices={indices}"
    )
    assert all(isinstance(index, int) for index in indices), (
        f"profile={profile.name}, observed_indices={indices}"
    )
    assert all(right > left for left, right in zip(indices, indices[1:])), (
        f"profile={profile.name}, observed_indices={indices}"
    )


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "profile",
    NETWORK_PROFILES,
    ids=lambda profile: profile.name,
)
async def test_session_client_disappears_and_reappears(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    alice = cli_pair["alice"]
    bob = cli_pair["bob"]

    def _status_name(status: object) -> str | None:
        if isinstance(status, str):
            return status
        if isinstance(status, dict) and len(status) == 1:
            only_key = next(iter(status.keys()))
            if isinstance(only_key, str):
                return only_key
        return None

    def _is_connected_event(event: dict) -> bool:
        if event.get("type") != "session_status":
            return False
        return _status_name(event.get("status")) == "Connected"

    alice_ready = await alice.expect_event(
        lambda event: event.get("type") == "ready", timeout=10.0
    )
    bob_ready = await bob.expect_event(
        lambda event: event.get("type") == "ready", timeout=10.0
    )
    assert alice_ready.get("type") == "ready"
    assert bob_ready.get("type") == "ready"

    alice_add_contact = await alice.send(
        {
            "cmd": "add_contact",
            "args": {"contact_id": "bob", "peer_id": bob.identity_peer_id},
        }
    )
    bob_add_contact = await bob.send(
        {
            "cmd": "add_contact",
            "args": {"contact_id": "alice", "peer_id": alice.identity_peer_id},
        }
    )
    assert alice_add_contact.get("ok") is True
    assert bob_add_contact.get("ok") is True

    start_response = await alice.send(
        {"cmd": "start_session", "args": {"contact_id": "bob"}}
    )
    assert start_response.get("ok") is True

    alice_connecting = await alice.expect_event(
        lambda event: event.get("type") == "session_status"
        and _status_name(event.get("status")) in {"Connecting", "Connected"},
        timeout=10.0,
    )
    assert _status_name(alice_connecting.get("status")) in {"Connecting", "Connected"}

    alice_stdout_before_restart = len(alice.stdout_lines())
    await bob.terminate()
    await asyncio.sleep(2.0)
    await bob.restart()
    bob_identity = getattr(bob, "identity", None)
    if not isinstance(bob_identity, Identity):
        raise AssertionError("bob identity missing before restart")
    await _set_identity_on_actor(bob, bob_identity)

    bob_start_manager = await bob.send({"cmd": "start_manager", "args": {}})
    assert bob_start_manager.get("ok") is True
    bob_add_contact_after_restart = await bob.send(
        {
            "cmd": "add_contact",
            "args": {"contact_id": "alice", "peer_id": alice.identity_peer_id},
        }
    )
    assert bob_add_contact_after_restart.get("ok") is True

    # simulate frontend starting sessions on launch
    start_response = await bob.send(
        {"cmd": "start_session", "args": {"contact_id": "alice"}}
    )
    assert start_response.get("ok") is True

    bob_session = await bob.expect_event(_is_connected_event, timeout=30.0)
    assert _status_name(bob_session.get("status")) == "Connected"

    alice_connected = await alice.expect_event(_is_connected_event, timeout=30.0)
    assert alice_connected.get("peer") == bob.identity_peer_id

    def _session_statuses(messages: list[dict]) -> list[str]:
        statuses: list[str] = []
        for message in messages:
            if message.get("kind") != "event" or message.get("type") != "session_status":
                continue
            status_name = _status_name(message.get("status"))
            if status_name:
                statuses.append(status_name)
        return statuses

    alice_after_restart = alice.stdout_lines()[alice_stdout_before_restart:]
    bob_after_restart = bob.stdout_lines()
    alice_statuses = _session_statuses(alice_after_restart)
    bob_statuses = _session_statuses(bob_after_restart)
    assert alice_statuses, "alice emitted no session_status events after restart"
    assert bob_statuses, "bob emitted no session_status events after restart"
    assert "Connected" in alice_statuses
    assert "Connected" in bob_statuses
    assert "Unknown" not in alice_statuses
    assert "Unknown" not in bob_statuses

    def _has_error_event(messages: list[dict]) -> bool:
        for message in messages:
            if message.get("kind") != "event":
                continue
            event_type = message.get("type")
            if event_type in {"Error", "error"}:
                return True
        return False

    assert not _has_error_event(alice_after_restart)
    assert not _has_error_event(bob_after_restart)


# How long a CLI may take to answer a command that waits for nothing.
START_MANAGER_ACK_BOUND_SECONDS = 10.0


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_start_manager_ack_precedes_active_event(
    topology: TopologyManager,
    binaries: dict[str, str],
    profile: NetworkProfile,
) -> None:
    _ = profile
    namespace = topology.client_namespaces[0]

    actor = CliProcess(
        binary_path=binaries["cli"],
        namespace=namespace,
        listen_port=0,
        bind_addresses=["0.0.0.0"],
        relay_url=topology.relay_url(namespace),
        dns_endpoint=topology.dns_endpoint(namespace),
        dns_origin_domain=topology.dns_origin_domain(namespace),
        pkarr_relay=topology.pkarr_relay(namespace),
    )

    try:
        await actor.start()
        await _set_identity_on_actor(actor, _generate_identity())

        # Nothing reaches the relay, so the manager cannot become active, and the ack
        # must not wait for it.
        await topology.cut(namespace)
        try:
            ack = await asyncio.wait_for(
                actor.send({"cmd": "start_manager", "args": {}}),
                timeout=START_MANAGER_ACK_BOUND_SECONDS,
            )
        except asyncio.TimeoutError as error:
            raise AssertionError(
                "start_manager was not acked while the manager could not become active; "
                "the wait-for-active path appears to have been restored"
            ) from error
        finally:
            await topology.restore(namespace)
        assert ack.get("ok") is True, f"start_manager ack failed: {ack}"

        await actor.expect_event(
            lambda event: _manager_state_from_event(event) == "Active",
            timeout=30.0,
        )
    finally:
        await actor.terminate()



# --- Race-fix coverage (docs/findings/2026-12-01-core-race-hunt) -------------

# Seconds between the exit of the caller's controller and its own hang-up. None hangs up
# on both sides at once. The delays aim at the teardown window of call_negotiation-1,
# which is only about 1 to 40 ms wide, so the sweep repeats.
DOUBLE_HANG_UP_OFFSETS: tuple[float | None, ...] = (None, None) + (
    0.0,
    0.0005,
    0.001,
    0.002,
    0.004,
    0.008,
    0.016,
) * 3
CALL_CONTROLLER_EXIT_LOG = 'event="call_controller_result"'

# Must match the in-call chat text in the chat_without_call_*.yaml scenarios.
IN_CALL_CHAT_TEXT = "In the call now — can you hear me? 🎧"


def _is_session_status(message: dict, peer: str | None, status_name: str) -> bool:
    return (
        message.get("kind") == "event"
        and message.get("type") == "session_status"
        and message.get("peer") == peer
        and _status_name(message.get("status")) == status_name
    )


async def _wait_for_message_since(
    actor: CliProcess,
    start_index: int,
    predicate,
    *,
    timeout: float,
    description: str,
) -> dict:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout
    while True:
        for message in actor.stdout_lines()[start_index:]:
            if predicate(message):
                return message
        if loop.time() >= deadline:
            recent = actor.stdout_lines()[start_index:][-40:]
            raise AssertionError(
                f"{description}: not observed within {timeout:.1f}s; "
                f"messages since baseline (last 40): {json.dumps(recent)}"
            )
        await asyncio.sleep(0.05)


async def _send_ok(
    actor: CliProcess,
    actor_name: str,
    command: dict,
    *,
    timeout: float = 20.0,
) -> dict:
    try:
        response = await asyncio.wait_for(actor.send(command), timeout=timeout)
    except asyncio.TimeoutError as exc:
        raise AssertionError(
            f"{actor_name} {command.get('cmd')} was not acked within {timeout:.1f}s"
        ) from exc
    assert response.get("ok") is True, f"{actor_name} {command.get('cmd')} failed: {response}"
    return response


async def _connect_pair_sessions(alice: CliProcess, bob: CliProcess) -> None:
    alice_peer_id = alice.identity_peer_id
    bob_peer_id = bob.identity_peer_id
    assert isinstance(alice_peer_id, str) and isinstance(bob_peer_id, str)
    await asyncio.gather(
        _add_contact(alice, "bob", bob_peer_id),
        _add_contact(bob, "alice", alice_peer_id),
    )
    alice_index = len(alice.stdout_lines())
    bob_index = len(bob.stdout_lines())
    await asyncio.gather(
        _send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}}),
        _send_ok(bob, "bob", {"cmd": "start_session", "args": {"contact_id": "alice"}}),
    )
    await asyncio.gather(
        _wait_for_message_since(
            alice,
            alice_index,
            lambda message: _is_session_status(message, bob_peer_id, "Connected"),
            timeout=45.0,
            description="alice session to bob Connected",
        ),
        _wait_for_message_since(
            bob,
            bob_index,
            lambda message: _is_session_status(message, alice_peer_id, "Connected"),
            timeout=45.0,
            description="bob session to alice Connected",
        ),
    )


async def _call_and_wait_connected_since(
    alice: CliProcess,
    bob: CliProcess,
    *,
    label: str,
) -> tuple[int, int]:
    """alice calls bob, bob accepts; returns the transcript indexes the call
    started at so callers can check what happened during this call."""
    alice_index = len(alice.stdout_lines())
    bob_index = len(bob.stdout_lines())
    await _send_ok(alice, "alice", {"cmd": "start_call", "args": {"contact_id": "bob"}})
    prompt = await _wait_for_message_since(
        bob,
        bob_index,
        lambda message: message.get("type") == "accept_call_prompt"
        and message.get("contact_id") == "alice",
        timeout=20.0,
        description=f"bob accept_call_prompt for {label}",
    )
    hint = (
        "a stale end_call permit from an earlier double hang-up must not end "
        "this call silently (call_negotiation-1)"
    )
    accept = await asyncio.wait_for(
        bob.send(
            {
                "cmd": "accept_call",
                "args": {"request_id": prompt.get("request_id"), "accept": True},
            }
        ),
        timeout=20.0,
    )
    assert accept.get("ok") is True, (
        f"bob could not accept {label}: the caller withdrew the offer before it "
        f"was answered; {hint}. ack={accept}"
    )
    await asyncio.gather(
        _wait_for_message_since(
            alice,
            alice_index,
            lambda message: _is_call_state(message, "Connected"),
            timeout=20.0,
            description=f"alice call_state Connected on {label}; {hint}",
        ),
        _wait_for_message_since(
            bob,
            bob_index,
            lambda message: _is_call_state(message, "Connected"),
            timeout=20.0,
            description=f"bob call_state Connected on {label}; {hint}",
        ),
    )
    return alice_index, bob_index


async def _wait_for_stderr_since(
    actor: CliProcess, start_index: int, needle: str, *, timeout: float
) -> bool:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout
    while loop.time() < deadline:
        if any(needle in line for line in actor.stderr_lines()[start_index:]):
            return True
        await asyncio.sleep(0.001)
    return False


async def _double_hang_up(alice: CliProcess, bob: CliProcess, offset: float | None) -> None:
    end_call = {"cmd": "end_call", "args": {}}
    if offset is None:
        await asyncio.gather(
            _send_ok(alice, "alice", end_call, timeout=15.0),
            _send_ok(bob, "bob", end_call, timeout=15.0),
        )
        return

    stderr_index = len(alice.stderr_lines())
    bob_hang_up = asyncio.create_task(_send_ok(bob, "bob", end_call, timeout=15.0))
    # Aiming only: hang up even without the log line. No assertion depends on it.
    await _wait_for_stderr_since(alice, stderr_index, CALL_CONTROLLER_EXIT_LOG, timeout=5.0)
    if offset > 0:
        await asyncio.sleep(offset)
    await _send_ok(alice, "alice", end_call, timeout=15.0)
    await bob_hang_up


def _assert_call_not_ended(actor_name: str, actor: CliProcess, start_index: int) -> None:
    """Ignores the CallEnded of an earlier call, which can arrive during this one."""
    messages = actor.stdout_lines()[start_index:]
    connected = next(message for message in messages if _is_call_state(message, "Connected"))
    ended = [
        message
        for message in messages
        if message.get("kind") == "event"
        and _is_call_state(message, "CallEnded")
        and message.get("call_id") == connected["call_id"]
    ]
    assert not ended, f"{actor_name} call ended without a hang-up: {ended}"


def _assert_only_in_call_chat_delivered(bob: CliProcess) -> None:
    received = [
        message.get("text")
        for message in bob.stdout_lines()
        if message.get("kind") == "event" and message.get("type") == "message_received"
    ]
    assert received == [IN_CALL_CHAT_TEXT], (
        "bob must receive only the chat sent inside the call; chat sent while no "
        "call was active must never be delivered into a later call "
        f"(protocol_transport-2). received={received}"
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_call_end_while_ringing_then_call(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """call_negotiation-2: a callee hang-up while ringing must not kill the next call."""
    _ = topology, profile
    await _run_scenario("call_end_while_ringing_then_call.yaml", cli_pair)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_call_double_hang_up_then_next_call_connects(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """call_negotiation-1: after a double hang-up the next call connects and stays up."""
    _ = topology, profile
    alice = cli_pair["alice"]
    bob = cli_pair["bob"]
    await _connect_pair_sessions(alice, bob)

    for round_index, offset in enumerate(DOUBLE_HANG_UP_OFFSETS):
        await _call_and_wait_connected_since(alice, bob, label=f"call {round_index}")
        await _double_hang_up(alice, bob, offset)

    alice_index, bob_index = await _call_and_wait_connected_since(
        alice, bob, label="the final call after the double hang-ups"
    )
    await asyncio.sleep(3.0)
    _assert_call_not_ended("alice", alice, alice_index)
    _assert_call_not_ended("bob", bob, bob_index)


async def _connect_with_parked_winning_dial(
    actors: dict[str, CliProcess],
) -> tuple[tuple[str, CliProcess], tuple[str, CliProcess]]:
    """Connects the pair on the dial that loses, and parks the winning one until
    session_connecting is released. Returns the winner and the loser."""
    winner, loser = sorted(actors.items(), key=lambda item: item[1].identity_peer_id)
    winner_name, winner_cli = winner
    loser_name, loser_cli = loser
    winner_index = len(winner_cli.stdout_lines())
    loser_index = len(loser_cli.stdout_lines())
    await _add_contact(winner_cli, loser_name, loser_cli.identity_peer_id)
    await _add_contact(loser_cli, winner_name, winner_cli.identity_peer_id)
    await _arm_stall(winner_cli, winner_name, "session_connecting", loser_name)
    start = {"cmd": "start_session", "args": {"contact_id": loser_name}}
    await _send_ok(winner_cli, winner_name, start)
    await _wait_for_stall(winner_cli, winner_index, "session_connecting", loser_name)
    start = {"cmd": "start_session", "args": {"contact_id": winner_name}}
    await _send_ok(loser_cli, loser_name, start)
    for name, actor, index, peer in (
        (winner_name, winner_cli, winner_index, loser_cli),
        (loser_name, loser_cli, loser_index, winner_cli),
    ):
        await _wait_for_message_since(
            actor,
            index,
            lambda message, peer=peer: _is_session_status(
                message, peer.identity_peer_id, "Connected"
            ),
            timeout=45.0,
            description=f"{name} session on the losing dial",
        )
    return winner, loser


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_hang_up_during_a_network_cut_stops_the_ringing(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """A hang-up stops the ringing although nothing the caller sends arrives and a new
    connection is about to replace the one that rings."""
    _ = profile
    (caller_name, caller), (callee_name, callee) = await _connect_with_parked_winning_dial(
        cli_pair
    )
    callee_index = len(callee.stdout_lines())
    await _send_ok(
        caller, caller_name, {"cmd": "start_call", "args": {"contact_id": callee_name}}
    )
    prompt = await _wait_for_message_since(
        callee,
        callee_index,
        lambda message: message.get("type") == "accept_call_prompt",
        timeout=20.0,
        description="the callee rings",
    )
    rings_since = asyncio.get_running_loop().time()

    await topology.cut(caller.namespace)
    await _send_ok(caller, caller_name, {"cmd": "end_call", "args": {}})
    await _release_stall(caller, caller_name, "session_connecting")
    await asyncio.sleep(1.0)
    await topology.restore(caller.namespace)

    await _wait_for_message_since(
        callee,
        callee_index,
        lambda message: message.get("type") == "accept_call_canceled"
        and message.get("request_id") == prompt["request_id"],
        timeout=20.0,
        description="the callee stops ringing",
    )
    rang_for = asyncio.get_running_loop().time() - rings_since
    assert rang_for < 8.0, f"the callee rang for {rang_for:.1f}s, until its offer expired"

    # Nothing of the call is left on either side.
    await _call_and_wait_connected_since(
        cli_pair["alice"], cli_pair["bob"], label="the call after the hang-up"
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_hang_up_right_before_a_manager_restart_stops_the_ringing(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """Saving network settings restarts the caller's manager, also just after a hang-up."""
    _ = profile
    # The caller sorts first, so its new connection replaces the callee's stale one. The
    # other way round, the callee would keep the stale one until it times out.
    (caller_name, caller), (callee_name, callee) = sorted(
        cli_pair.items(), key=lambda item: item[1].identity_peer_id
    )
    await _connect_pair_sessions(cli_pair["alice"], cli_pair["bob"])
    loop = asyncio.get_running_loop()
    # The app pauses a caller that gives up on more calls in a row.
    for round_index in range(3):
        callee_index = len(callee.stdout_lines())
        await _send_ok(
            caller, caller_name, {"cmd": "start_call", "args": {"contact_id": callee_name}}
        )
        prompt = await _wait_for_message_since(
            callee,
            callee_index,
            lambda message: message.get("type") == "accept_call_prompt",
            timeout=30.0,
            description=f"the callee rings in round {round_index}",
        )
        rings_since = loop.time()

        # Cut the caller off until its old endpoint closes, so that only the restarted
        # manager can deliver the hang-up.
        await topology.cut(caller.namespace)
        await topology.reset_tcp(caller.namespace)
        await _send_ok(caller, caller_name, {"cmd": "end_call", "args": {}})
        caller_index = len(caller.stdout_lines())
        restart = _start_teardown(caller, {"cmd": "restart_manager", "args": {}})
        # The next manager starts once the previous one has closed its endpoint.
        await _wait_for_message_since(
            caller,
            caller_index,
            lambda message: _manager_state_from_event(message) == "Starting",
            timeout=10.0,
            description=f"the caller's next manager starts in round {round_index}",
        )
        await topology.allow_tcp(caller.namespace)
        await topology.restore(caller.namespace)
        await _expect_teardown_ack(
            restart,
            caller_name,
            "restart_manager",
            finding="FIX-13",
            situation=f"in round {round_index}",
        )

        await _wait_for_message_since(
            callee,
            callee_index,
            lambda message: message.get("type") == "accept_call_canceled"
            and message.get("request_id") == prompt["request_id"],
            timeout=20.0,
            description=f"the callee stops ringing in round {round_index}",
        )
        rang_for = loop.time() - rings_since
        # An offer expires by itself after ten seconds.
        assert rang_for < 8.0, (
            f"the callee rang for {rang_for:.1f}s in round {round_index}, until the offer expired"
        )


# When the peer hangs up after both users have called each other, while the winning
# connection takes over. The outcome depends on what arrives first.
CROSSED_HANG_UP_OFFSETS = (0.0, 0.01, 0.05, 0.2)


@pytest.mark.asyncio
@pytest.mark.parametrize("hang_up_after", CROSSED_HANG_UP_OFFSETS)
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_hang_up_on_crossed_calls_leaves_nobody_in_a_call_alone(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
    hang_up_after: float,
) -> None:
    """Both users call each other while the connection is replaced, and one hangs up. The other
    one's call either ends or rings at the first one, who can take it."""
    _ = topology, profile
    (staying_name, staying), (leaving_name, leaving) = await _connect_with_parked_winning_dial(
        cli_pair
    )
    staying_index = len(staying.stdout_lines())
    await asyncio.gather(
        _send_ok(
            staying, staying_name, {"cmd": "start_call", "args": {"contact_id": leaving_name}}
        ),
        _send_ok(
            leaving, leaving_name, {"cmd": "start_call", "args": {"contact_id": staying_name}}
        ),
    )
    await _release_stall(staying, staying_name, "session_connecting")
    await asyncio.sleep(hang_up_after)
    leaving_index = len(leaving.stdout_lines())
    await _send_ok(leaving, leaving_name, {"cmd": "end_call", "args": {}})

    def open_prompt() -> dict | None:
        """The prompt that no later message closed."""
        messages = leaving.stdout_lines()[leaving_index:]
        closed = {
            message.get("request_id")
            for message in messages
            if message.get("type") == "accept_call_canceled"
        }
        for message in messages:
            if message.get("type") == "accept_call_prompt" and message["request_id"] not in closed:
                return message
        return None

    def outcome() -> str | None:
        if open_prompt() is not None:
            return "rings"
        for message in staying.stdout_lines()[staying_index:]:
            if message.get("kind") == "event" and _is_call_state(message, "CallEnded"):
                return "ended"
        return None

    # An offer that nobody answers ends after twelve seconds.
    deadline = asyncio.get_running_loop().time() + 20.0
    while (result := outcome()) is None:
        assert asyncio.get_running_loop().time() < deadline, (
            f"{staying_name} is in a call that {leaving_name} left: "
            f"{staying.stdout_lines()[staying_index:][-10:]}"
        )
        await asyncio.sleep(0.05)
    if result == "rings":
        prompt = open_prompt()
        assert prompt is not None, f"{leaving_name} stopped ringing"
        accept = {"request_id": prompt["request_id"], "accept": True}
        await _send_ok(leaving, leaving_name, {"cmd": "accept_call", "args": accept})
        for name, actor, index in (
            (staying_name, staying, staying_index),
            (leaving_name, leaving, leaving_index),
        ):
            await _wait_for_message_since(
                actor,
                index,
                lambda message: _is_call_state(message, "Connected"),
                timeout=20.0,
                description=f"{name} connects the call that goes on",
            )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_chat_without_call_does_not_block(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """protocol_transport-1 (and -2): ten chats without a call are acked promptly."""
    _ = topology, profile
    await _run_scenario("chat_without_call_does_not_block.yaml", cli_pair)
    _assert_only_in_call_chat_delivered(cli_pair["bob"])


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_chat_without_call_not_flushed_into_call(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """protocol_transport-2: chat sent outside a call never shows up in a later call."""
    _ = topology, profile
    await _run_scenario("chat_without_call_not_flushed_into_call.yaml", cli_pair)
    _assert_only_in_call_chat_delivered(cli_pair["bob"])


# --- Forced interleavings through CLI frontend stalls --------------------------

# Longer than the 3 s that closing an endpoint can take, and shorter than the 15 s for
# which a ghost session would hold the teardown.
TEARDOWN_ACK_BOUND_SECONDS = 10.0
# How long the manager needs after Stopped to cancel its dials and drain its sessions.
# Aiming only: no assertion depends on it.
TEARDOWN_AIM_GRACE_SECONDS = 0.3


def _is_callback_stalled(message: dict, kind: str, contact_id: str | None = None) -> bool:
    return (
        message.get("kind") == "event"
        and message.get("type") == "callback_stalled"
        and message.get("callback") == kind
        and (contact_id is None or message.get("contact_id") == contact_id)
    )


async def _arm_stall(
    actor: CliProcess, actor_name: str, kind: str, contact_id: str | None = None
) -> None:
    args: dict = {"kind": kind}
    if contact_id is not None:
        args["contact_id"] = contact_id
    await _send_ok(actor, actor_name, {"cmd": "stall_callback", "args": args}, timeout=5.0)


async def _release_stall(actor: CliProcess, actor_name: str, kind: str) -> None:
    # Answered by the CLI's dispatcher even while a teardown command blocks.
    await _send_ok(
        actor, actor_name, {"cmd": "release_callback", "args": {"kind": kind}}, timeout=5.0
    )


async def _release_stall_during_shutdown(
    actor: CliProcess, actor_name: str, kind: str, shutdown: asyncio.Task
) -> None:
    """Releases a parked callback while shutdown may still be running.

    Only a CLI that has acked its shutdown may leave the release unanswered.
    """
    if shutdown.done():
        return
    release = asyncio.create_task(_release_stall(actor, actor_name, kind))
    await asyncio.wait({release, shutdown}, return_when=asyncio.FIRST_COMPLETED)
    if not release.done():
        release.cancel()
        with suppress(asyncio.CancelledError):
            await release
        return
    if release.exception() is not None and not shutdown.done():
        # The write or ack may have failed because the CLI is exiting after its
        # shutdown ack, which the harness may not have read yet.
        await asyncio.wait({shutdown}, timeout=TEARDOWN_ACK_BOUND_SECONDS)
    if not shutdown.done():
        release.result()


async def _wait_for_stall(
    actor: CliProcess,
    start_index: int,
    kind: str,
    contact_id: str | None = None,
    *,
    timeout: float = 30.0,
) -> dict:
    return await _wait_for_message_since(
        actor,
        start_index,
        lambda message: _is_callback_stalled(message, kind, contact_id),
        timeout=timeout,
        description=f"{kind} callback parked on the stall",
    )


async def _aim_after_manager_teardown(actor: CliProcess, start_index: int) -> bool:
    try:
        await _wait_for_message_since(
            actor,
            start_index,
            lambda message: _manager_state_from_event(message) == "Stopped",
            timeout=10.0,
            description="manager_active Stopped",
        )
    except AssertionError:
        return False
    await asyncio.sleep(TEARDOWN_AIM_GRACE_SECONDS)
    return True


def _start_teardown(actor: CliProcess, command: dict) -> asyncio.Task:
    return asyncio.create_task(actor.send(command))


async def _expect_teardown_ack(
    task: asyncio.Task, actor_name: str, command: str, *, finding: str, situation: str
) -> None:
    try:
        response = await asyncio.wait_for(task, timeout=TEARDOWN_ACK_BOUND_SECONDS)
    except asyncio.TimeoutError as exc:
        raise AssertionError(
            f"{actor_name} {command} did not return within "
            f"{TEARDOWN_ACK_BOUND_SECONDS:.0f}s {situation} ({finding})"
        ) from exc
    assert response.get("ok") is True, f"{actor_name} {command} failed: {response}"


async def _expect_clean_exit(actor: CliProcess, actor_name: str) -> None:
    try:
        exit_code = await actor.wait_exit(timeout=10.0)
    except asyncio.TimeoutError as exc:
        raise AssertionError(f"{actor_name} acked shutdown but did not exit within 10s") from exc
    assert exit_code == 0, f"{actor_name} exited with {exit_code} after shutdown"


async def _add_pair_contacts(alice: CliProcess, bob: CliProcess) -> tuple[str, str]:
    alice_peer_id = alice.identity_peer_id
    bob_peer_id = bob.identity_peer_id
    assert isinstance(alice_peer_id, str) and isinstance(bob_peer_id, str)
    await asyncio.gather(
        _add_contact(alice, "bob", bob_peer_id),
        _add_contact(bob, "alice", alice_peer_id),
    )
    return alice_peer_id, bob_peer_id


async def _expect_fresh_session(
    alice: CliProcess, bob: CliProcess, alice_peer_id: str, bob_peer_id: str
) -> None:
    alice_index = len(alice.stdout_lines())
    bob_index = len(bob.stdout_lines())
    await _send_ok(
        alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}}, timeout=30.0
    )
    await asyncio.gather(
        _wait_for_message_since(
            alice,
            alice_index,
            lambda message: _is_session_status(message, bob_peer_id, "Connected"),
            timeout=60.0,
            description="alice fresh session to bob Connected",
        ),
        _wait_for_message_since(
            bob,
            bob_index,
            lambda message: _is_session_status(message, alice_peer_id, "Connected"),
            timeout=60.0,
            description="bob fresh session to alice Connected",
        ),
    )


async def _expect_no_ghost_session(
    alice: CliProcess, bob_peer_id: str, finding: str, release_index: int
) -> None:
    # alice's real session connected before the removal, so a later Connected is a ghost.
    # Watch for longer than a dial needs to land.
    await asyncio.sleep(12.0)
    ghosts = [
        message
        for message in alice.stdout_lines()[release_index:]
        if _is_session_status(message, bob_peer_id, "Connected")
    ]
    assert not ghosts, (
        "alice reports a live session for the contact she deleted while its "
        f"session was being set up (ghost session, {finding}): {ghosts[:3]}"
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_manager_restart_with_stalled_stopped_callback(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """state_lifecycle-1: restart_manager must not wait for a stalled Stopped callback."""
    _ = topology, profile
    alice = cli_pair["alice"]
    bob = cli_pair["bob"]
    await _connect_pair_sessions(alice, bob)
    alice_peer_id, bob_peer_id = alice.identity_peer_id, bob.identity_peer_id
    assert isinstance(alice_peer_id, str) and isinstance(bob_peer_id, str)

    await _arm_stall(alice, "alice", "manager_stopped")
    restart = _start_teardown(alice, {"cmd": "restart_manager"})
    await _expect_teardown_ack(
        restart,
        "alice",
        "restart_manager",
        finding="state_lifecycle-1",
        situation="while the frontend's Stopped callback was stalled",
    )
    await _release_stall(alice, "alice", "manager_stopped")
    await _expect_fresh_session(alice, bob, alice_peer_id, bob_peer_id)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_shutdown_with_stalled_stopped_callback(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """state_lifecycle-1: shutdown completes although the Stopped callback is stalled."""
    _ = topology, profile
    alice = cli_pair["alice"]
    await _connect_pair_sessions(alice, cli_pair["bob"])

    await _arm_stall(alice, "alice", "manager_stopped")
    shutdown = _start_teardown(alice, {"cmd": "shutdown"})
    await _expect_teardown_ack(
        shutdown,
        "alice",
        "shutdown",
        finding="state_lifecycle-1",
        situation="while the frontend's Stopped callback was stalled",
    )
    await _expect_clean_exit(alice, "alice")


async def _park_outgoing_dial(alice: CliProcess) -> None:
    """alice dials bob; the dial parks in her frontend's Connecting callback,
    before it registers for teardown cancellation (manager_dials-1)."""
    index = len(alice.stdout_lines())
    await _arm_stall(alice, "alice", "session_connecting", "bob")
    await _send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}})
    await _wait_for_stall(alice, index, "session_connecting", "bob")


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_session_restart_manager_with_parked_outgoing_dial(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """manager_dials-1: a dial parked in the Connecting callback across restart_manager."""
    _ = topology, profile
    alice = cli_pair["alice"]
    bob = cli_pair["bob"]
    alice_peer_id, bob_peer_id = await _add_pair_contacts(alice, bob)
    await _park_outgoing_dial(alice)

    teardown_index = len(alice.stdout_lines())
    restart = _start_teardown(alice, {"cmd": "restart_manager"})
    await _aim_after_manager_teardown(alice, teardown_index)
    await _release_stall(alice, "alice", "session_connecting")
    await _expect_teardown_ack(
        restart,
        "alice",
        "restart_manager",
        finding="manager_dials-1",
        situation="after the dial parked in the Connecting callback was released",
    )
    await _expect_fresh_session(alice, bob, alice_peer_id, bob_peer_id)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_session_remove_contact_with_parked_outgoing_dial(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    """manager_dials-1: deleting bob must not disturb a parked dial to carol."""
    _ = profile
    await _remove_contact_while_parked(
        room_cli_three.actors,
        stall_kind="session_connecting",
        park=_park_dial_to_carol,
        finding="manager_dials-1",
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_session_shutdown_with_parked_outgoing_dial(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """manager_dials-1: shutdown with a dial parked in the Connecting callback exits."""
    _ = topology, profile
    alice = cli_pair["alice"]
    await _add_pair_contacts(alice, cli_pair["bob"])
    await _park_outgoing_dial(alice)

    teardown_index = len(alice.stdout_lines())
    shutdown = _start_teardown(alice, {"cmd": "shutdown"})
    await _aim_after_manager_teardown(alice, teardown_index)
    await _release_stall_during_shutdown(alice, "alice", "session_connecting", shutdown)
    await _expect_teardown_ack(
        shutdown,
        "alice",
        "shutdown",
        finding="manager_dials-1",
        situation="after the dial parked in the Connecting callback was released",
    )
    await _expect_clean_exit(alice, "alice")


async def _park_dial_to_carol(alice: CliProcess, carol: CliProcess) -> None:
    _ = carol
    index = len(alice.stdout_lines())
    await _arm_stall(alice, "alice", "session_connecting", "carol")
    await _send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "carol"}})
    await _wait_for_stall(alice, index, "session_connecting", "carol")


async def _remove_contact_while_parked(
    actors: dict[str, CliProcess],
    *,
    stall_kind: str,
    park,
    finding: str,
) -> None:
    alice, bob, carol = actors["alice"], actors["bob"], actors["carol"]
    alice_peer_id = alice.identity_peer_id
    bob_peer_id = bob.identity_peer_id
    carol_peer_id = carol.identity_peer_id
    assert all(isinstance(peer, str) for peer in (alice_peer_id, bob_peer_id, carol_peer_id))
    await asyncio.gather(
        _add_contact(alice, "bob", bob_peer_id),
        _add_contact(alice, "carol", carol_peer_id),
        _add_contact(bob, "alice", alice_peer_id),
        _add_contact(carol, "alice", alice_peer_id),
    )
    index = len(alice.stdout_lines())
    await _send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}})
    await _wait_for_message_since(
        alice,
        index,
        lambda message: _is_session_status(message, bob_peer_id, "Connected"),
        timeout=45.0,
        description="alice session to bob Connected",
    )
    await park(alice, carol)

    # Removal leaves the manager running, so the ack means that bob is gone while the
    # parked call is still in flight.
    removal_index = len(alice.stdout_lines())
    await _send_ok(
        alice,
        "alice",
        {"cmd": "remove_contact", "args": {"id": "bob"}},
        timeout=TEARDOWN_ACK_BOUND_SECONDS,
    )
    release_index = len(alice.stdout_lines())
    await _release_stall(alice, "alice", stall_kind)
    await _expect_no_ghost_session(alice, bob_peer_id, finding, release_index)

    # The manager kept running: start_session returns promptly and the parked
    # bystander's session to carol connects.
    carol_index = len(alice.stdout_lines())
    try:
        response = await asyncio.wait_for(
            alice.send({"cmd": "start_session", "args": {"contact_id": "carol"}}), timeout=30.0
        )
    except asyncio.TimeoutError as exc:
        raise AssertionError(
            "alice start_session to carol did not return within 30s after deleting "
            f"bob ({finding})"
        ) from exc
    assert response.get("ok") is True, (
        f"alice start_session to carol failed after deleting bob ({finding}). ack={response}"
    )
    await _wait_for_message_since(
        alice,
        carol_index,
        lambda message: _is_session_status(message, carol_peer_id, "Connected"),
        timeout=60.0,
        description=f"alice session to carol Connected after deleting bob ({finding})",
    )
    stops = [
        message
        for message in alice.stdout_lines()[removal_index:]
        if _manager_state_from_event(message) == "Stopped"
    ]
    assert not stops, (
        f"deleting bob stopped alice's manager under the parked call ({finding}): {stops}"
    )


async def _room_with_bob_and_carol(group: RoomCliGroup) -> tuple[list[str], dict[str, CliProcess]]:
    actors = group.actors
    members = _room_member_peer_ids(actors)
    await _add_all_contacts(actors)
    remaining = {name: actor for name, actor in actors.items() if name != "alice"}
    await asyncio.gather(
        *(_join_room_from_actor(name, actor, members) for name, actor in remaining.items())
    )
    await wait_for_room_mesh_connected(remaining, timeout=120.0)
    return members, remaining


async def _dispatch_join(alice: CliProcess, members: list[str]) -> None:
    await _send_ok(
        alice, "alice", {"cmd": "join_room", "args": {"members": members, "wait": False}}
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_end_call_during_join_setup_leaves_room(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    """room_controller-1: end_call while join_room owns the slot but has not published.

    The pending join still admits bob and carol, so they may see alice join and leave.
    Only her last membership event has to be a leave.
    """
    _ = profile
    actors = room_cli_three.actors
    alice = actors["alice"]
    alice_peer_id = alice.identity_peer_id
    members, remaining = await _room_with_bob_and_carol(room_cli_three)

    join_index = len(alice.stdout_lines())
    await _arm_stall(alice, "alice", "audio_input_sample_rate")
    await _dispatch_join(alice, members)
    await _wait_for_stall(alice, join_index, "audio_input_sample_rate", timeout=15.0)

    await _send_ok(alice, "alice", {"cmd": "end_call", "args": {}}, timeout=15.0)
    peer_indexes = {name: len(actor.stdout_lines()) for name, actor in remaining.items()}
    await _release_stall(alice, "alice", "audio_input_sample_rate")
    await _wait_for_message_since(
        alice,
        join_index,
        lambda message: message.get("type") == "join_room_result",
        timeout=30.0,
        description="alice join_room_result",
    )

    # Long enough for a room alice wrongly published to reach bob and carol.
    await asyncio.sleep(5.0)

    def alice_membership(name: str) -> list[str]:
        events = []
        for message in remaining[name].stdout_lines()[peer_indexes[name]:]:
            for kind in ("RoomJoin", "RoomLeave"):
                if _room_peer_from_state(message, kind) == alice_peer_id:
                    events.append(kind)
        return events

    # A handshake admitted while the join was pending is torn down by the
    # cancellation; allow its leave a bounded moment to arrive.
    deadline = asyncio.get_running_loop().time() + 10.0
    while any(alice_membership(name)[-1:] == ["RoomJoin"] for name in remaining):
        if asyncio.get_running_loop().time() >= deadline:
            break
        await asyncio.sleep(0.2)
    for name in remaining:
        membership = alice_membership(name)
        assert membership[-1:] != ["RoomJoin"], (
            f"{name} still has alice in the room although she hung up during "
            f"the join (room_controller-1): {membership}"
        )
    alice_room_states = [
        message
        for message in alice.stdout_lines()[join_index:]
        if message.get("type") == "call_state"
        and message.get("state") in ("Waiting", "Connected")
    ]
    assert not alice_room_states, (
        f"alice entered the room after hanging up during the join "
        f"(room_controller-1): {alice_room_states}"
    )
    alice_joins = [
        message
        for message in alice.stdout_lines()[join_index:]
        if _room_peer_from_state(message, "RoomJoin") is not None
    ]
    assert not alice_joins, f"alice joined room peers after end_call: {alice_joins}"

    await _join_room_from_actor("alice", alice, members)
    await wait_for_room_mesh_connected(actors, timeout=120.0)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_shutdown_during_join_setup_exits(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    """room_controller-3: shutdown while the room controller is opening the input."""
    _ = profile
    alice = room_cli_three.actors["alice"]
    members, remaining = await _room_with_bob_and_carol(room_cli_three)

    join_index = len(alice.stdout_lines())
    await _arm_stall(alice, "alice", "audio_input_open")
    await _dispatch_join(alice, members)
    await _wait_for_stall(alice, join_index, "audio_input_open", timeout=15.0)

    teardown_index = len(alice.stdout_lines())
    shutdown = _start_teardown(alice, {"cmd": "shutdown"})
    await _aim_after_manager_teardown(alice, teardown_index)
    await _release_stall_during_shutdown(alice, "alice", "audio_input_open", shutdown)
    await _expect_teardown_ack(
        shutdown,
        "alice",
        "shutdown",
        finding="room_controller-3",
        situation="after the room controller parked in setup_input was released",
    )
    await _expect_clean_exit(alice, "alice")
    await wait_for_room_mesh_connected(remaining, timeout=120.0)



@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_cancelled_join_releases_slot_for_retry(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    """room_controller-2: a dropped join_room future must not hold the RoomCall slot.

    The join is cancelled while it parks just before it starts the room controller.
    """
    _ = profile
    actors = room_cli_three.actors
    alice = actors["alice"]
    members, _remaining = await _room_with_bob_and_carol(room_cli_three)
    cancelled_id = f"join-cancelled-{uuid.uuid4()}"
    retry_id = f"join-retry-{uuid.uuid4()}"

    join_index = len(alice.stdout_lines())
    await _arm_stall(alice, "alice", "audio_input_sample_rate")
    await _arm_stall(alice, "alice", "audio_input_open")
    await _send_ok(
        alice,
        "alice",
        {"id": cancelled_id, "cmd": "join_room", "args": {"members": members, "wait": False}},
    )
    await _wait_for_stall(alice, join_index, "audio_input_sample_rate", timeout=15.0)
    await _send_ok(
        alice, "alice", {"cmd": "cancel_join", "args": {"request_id": cancelled_id}}
    )

    orphan_index = len(alice.stdout_lines())
    await _release_stall(alice, "alice", "audio_input_sample_rate")
    # An orphaned controller parks here and owns the slot. The slot may also be released
    # without opening the input, so this is only observed.
    try:
        await _wait_for_stall(alice, orphan_index, "audio_input_open", timeout=5.0)
        orphan_parked = True
    except AssertionError:
        orphan_parked = False

    retry_index = len(alice.stdout_lines())
    await _send_ok(
        alice,
        "alice",
        {"id": retry_id, "cmd": "join_room", "args": {"members": members, "wait": False}},
    )
    # The retry either fails at once (slot leaked) or claims the slot and
    # reaches its own input open, which is still stalled.
    outcome = await _wait_for_message_since(
        alice,
        retry_index,
        lambda message: (
            message.get("type") == "join_room_result"
            and message.get("request_id") == retry_id
        )
        or _is_callback_stalled(message, "audio_input_open"),
        timeout=15.0,
        description="retry join_room claimed the slot or finished",
    )
    if outcome.get("type") == "join_room_result":
        assert outcome.get("ok") is True, (
            "join_room retried right after a cancelled join failed: the dropped "
            "join's orphaned controller still owns the RoomCall slot "
            f"(room_controller-2). orphan_parked_in_input_open={orphan_parked} "
            f"result={outcome}"
        )

    await _release_stall(alice, "alice", "audio_input_open")
    result = await _wait_for_message_since(
        alice,
        retry_index,
        lambda message: message.get("type") == "join_room_result"
        and message.get("request_id") == retry_id,
        timeout=30.0,
        description="retry join_room_result",
    )
    assert result.get("ok") is True, f"alice retry join_room failed: {result}"
    await wait_for_room_mesh_connected(actors, timeout=120.0)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_call_crashed_accept_prompt_releases_callee(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    """call_negotiation-3: a crashed accept prompt must not leak the callee's call slot.

    bob calls carol, because a call back to alice would count as glare and hide a leak.
    """
    _ = profile
    actors = room_cli_three.actors
    alice, bob, carol = actors["alice"], actors["bob"], actors["carol"]
    peers = {name: actor.identity_peer_id for name, actor in actors.items()}
    assert all(isinstance(peer, str) for peer in peers.values())
    await asyncio.gather(
        _add_contact(alice, "bob", peers["bob"]),
        _add_contact(bob, "alice", peers["alice"]),
        _add_contact(bob, "carol", peers["carol"]),
        _add_contact(carol, "bob", peers["bob"]),
    )
    indexes = {name: len(actor.stdout_lines()) for name, actor in actors.items()}
    await asyncio.gather(
        _send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}}),
        _send_ok(bob, "bob", {"cmd": "start_session", "args": {"contact_id": "carol"}}),
    )
    for owner, peer in (("alice", "bob"), ("bob", "alice"), ("bob", "carol"), ("carol", "bob")):
        await _wait_for_message_since(
            actors[owner],
            indexes[owner],
            lambda message, peer=peer: _is_session_status(message, peers[peer], "Connected"),
            timeout=45.0,
            description=f"{owner} session to {peer} Connected",
        )

    await _send_ok(
        bob, "bob", {"cmd": "crash_accept_prompt", "args": {"contact_id": "alice"}}
    )
    loop = asyncio.get_running_loop()
    alice_index = len(alice.stdout_lines())
    bob_index = len(bob.stdout_lines())
    started = loop.time()
    await _send_ok(alice, "alice", {"cmd": "start_call", "args": {"contact_id": "bob"}})
    await _wait_for_message_since(
        bob,
        bob_index,
        lambda message: message.get("type") == "callback_crashed",
        timeout=20.0,
        description="bob's accept prompt crashed",
    )
    # Promptness is asserted last, so that a leaked slot fails the test first.
    await _wait_for_message_since(
        alice,
        alice_index,
        lambda message: _is_call_state(message, "CallEnded"),
        timeout=20.0,
        description="alice call_state CallEnded after bob's prompt crashed",
    )
    caller_ended_after = loop.time() - started

    bob_index = len(bob.stdout_lines())
    carol_index = len(carol.stdout_lines())
    response = await asyncio.wait_for(
        bob.send({"cmd": "start_call", "args": {"contact_id": "carol"}}), timeout=20.0
    )
    assert response.get("ok") is True, (
        "bob cannot call carol after his accept prompt for alice crashed: the "
        f"crashed prompt leaked his PendingIncoming call slot (call_negotiation-3). ack={response}"
    )
    prompt = await _wait_for_message_since(
        carol,
        carol_index,
        lambda message: message.get("type") == "accept_call_prompt"
        and message.get("contact_id") == "bob",
        timeout=20.0,
        description="carol accept_call_prompt for bob's call",
    )
    await _send_ok(
        carol,
        "carol",
        {"cmd": "accept_call", "args": {"request_id": prompt.get("request_id"), "accept": True}},
    )
    await asyncio.gather(
        _wait_for_message_since(
            carol,
            carol_index,
            lambda message: _is_call_state(message, "Connected"),
            timeout=20.0,
            description="carol Connected on bob's call",
        ),
        _wait_for_message_since(
            bob,
            bob_index,
            lambda message: _is_call_state(message, "Connected"),
            timeout=20.0,
            description="bob Connected on his call to carol",
        ),
    )

    assert caller_ended_after < 5.0, (
        f"alice waited {caller_ended_after:.1f}s for her call to end after bob's "
        "prompt crashed; the crashed prompt must reject the call instead of "
        "leaving the caller to her 10 s hello timeout (call_negotiation-3)"
    )


async def _command_output(*command: str) -> str:
    process = await asyncio.create_subprocess_exec(
        *command, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT
    )
    output, _ = await process.communicate()
    return output.decode(errors="replace")


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_network_profile_shapes_what_each_client_sends(
    topology: TopologyManager,
    profile: NetworkProfile,
) -> None:
    """The scenarios pass on any network, so they cannot show a profile that was not applied."""
    alice, bob = topology.client_namespaces
    for namespace in (alice, bob):
        interface = topology._client_ifaces[namespace]
        shown = await _command_output(
            "ip", "netns", "exec", namespace, "tc", "qdisc", "show", "dev", interface
        )
        # Newer versions of tc also print the seed of the random loss.
        qdisc = re.sub(r" seed \d+$", "", " ".join(shown.split()))
        if profile.delay_ms == 0 and profile.loss_pct == 0:
            assert "netem" not in qdisc, f"{namespace} shapes a clean profile: {qdisc}"
            continue
        correlation = " 25%" if profile.burst_loss else ""
        shaping = (
            f"delay {profile.delay_ms}ms {profile.jitter_ms}ms "
            f"loss {profile.loss_pct:g}%{correlation}"
        )
        assert qdisc.startswith("qdisc netem") and qdisc.endswith(shaping), (
            f"{namespace}: expected {shaping!r} in {qdisc!r}"
        )

    if profile.delay_ms == 0:
        return
    _, bob_address = TopologyManager._client_addresses(topology._worker_index, 2, 1)
    ping = await _command_output(
        "ip", "netns", "exec", alice, "ping", "-c", "8", "-i", "0.2", "-q", bob_address
    )
    fastest = re.search(r"= ([0-9.]+)/", ping)
    assert fastest is not None, f"no reply from {bob_address}: {ping}"
    # The request and the reply each wait at least the delay less the jitter.
    assert float(fastest.group(1)) >= 2 * (profile.delay_ms - profile.jitter_ms), ping


@pytest.mark.asyncio
async def test_topology_teardown_removes_what_setup_created(worker_tag: str) -> None:
    manager = TopologyManager(worker_id=f"{worker_tag}-teardown")
    gateways = [
        TopologyManager._interface_names(manager._worker_index, index)[0] for index in range(2)
    ]

    async def present() -> list[str]:
        namespaces = (await _command_output("ip", "netns", "list")).split()
        forwarding = await _command_output("iptables", "-S", "FORWARD")
        links = await _command_output("ip", "-o", "link", "show")
        found = [name for name in manager_namespaces if name in namespaces]
        for gateway in gateways:
            found += [
                rule
                for rule in (f"-i {gateway} -j ACCEPT", f"-o {gateway} -j ACCEPT")
                if f"-A FORWARD {rule}" in forwarding
            ]
            found += [gateway] if f": {gateway}@" in links else []
        return found

    try:
        await manager.setup(num_clients=2, profile=NETWORK_PROFILES[0])
        manager_namespaces = list(manager.client_namespaces)
        created = await present()
    finally:
        await manager.teardown()

    assert len(created) == 8, f"setup left out a namespace, a link or a rule: {created}"
    assert await present() == []

