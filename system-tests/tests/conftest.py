"""The networks and CLIs that the tests ask for."""

from __future__ import annotations

import asyncio
import json
from collections.abc import AsyncIterator
from datetime import datetime
from pathlib import Path

import pytest
import pytest_asyncio

# pytest explains a failed assert only in modules that it knows as tests.
pytest.register_assert_rewrite(
    "harness.clients", "tests.harness.scenario.scripted_actor", "tests.launchers.stand_in_commands"
)

from harness.clients.identity import (
    generate_identity,
    set_identity_on_actor,
    wait_for_pkarr_published,
)
from harness.clients.messages import wait_for_relay_ready
from harness.clients.rooms import RoomCliGroup
from harness.evidence import (
    capture_dns_server_logs,
    capture_live_topology_artifacts,
    sanitize_nodeid,
)
from harness.process import CliProcess, start_all, terminate_all
from harness.topology import NetworkProfile, TopologyManager

ROOM_THREE_ACTORS = ["alice", "bob", "carol"]
ROOM_FOUR_ACTORS = ["alice", "bob", "carol", "dave"]
ROOM_TWENTY_ACTORS = [f"peer{index:02d}" for index in range(1, 21)]


def _cli_group(
    *,
    topology: TopologyManager,
    binaries: dict[str, str],
    actor_names: list[str],
    capture_audio_frame_indices: bool = False,
) -> dict[str, CliProcess]:
    return {
        actor_name: CliProcess(
            binary_path=binaries["cli"],
            namespace=namespace,
            listen_port=0,
            bind_addresses=["0.0.0.0"],
            relay_url=topology.relay_url,
            pkarr_relay=topology.pkarr_relay,
            capture_audio_frame_indices=capture_audio_frame_indices,
        )
        for actor_name, namespace in zip(actor_names, topology.client_namespaces)
    }


async def _start_cli_group(actors: dict[str, CliProcess], topology: TopologyManager) -> None:
    """Starts the group and brings every actor online. The caller owns the
    actors and stops them whether or not this succeeds."""
    await start_all(actors.values())
    await asyncio.gather(
        *(set_identity_on_actor(actor, generate_identity()) for actor in actors.values())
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


async def _room_cli_group_fixture(
    *,
    profile: NetworkProfile,
    worker_tag: str,
    binaries: dict[str, str],
    actor_names: list[str],
    request: pytest.FixtureRequest,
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
        actors = _cli_group(
            topology=topology,
            binaries=binaries,
            actor_names=actor_names,
            capture_audio_frame_indices=request.node.get_closest_marker("capture_audio_frame_indices")
            is not None,
        )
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
            artifact_dir = artifacts_root / f"{sanitize_nodeid(request.node.nodeid)}__{timestamp}"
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
        relay_url=topology.relay_url,
        pkarr_relay=topology.pkarr_relay,
        capture_audio_frame_indices=capture_audio_frame_indices,
    )
    bob = CliProcess(
        binary_path=binaries["cli"],
        namespace=bob_namespace,
        listen_port=0,
        bind_addresses=["0.0.0.0"],
        relay_url=topology.relay_url,
        pkarr_relay=topology.pkarr_relay,
        capture_audio_frame_indices=capture_audio_frame_indices,
    )
    test_failed = False
    try:
        await alice.start()
        await bob.start()

        await set_identity_on_actor(alice, generate_identity())
        await set_identity_on_actor(bob, generate_identity())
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
                nodeid = sanitize_nodeid(request.node.nodeid)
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
    request: pytest.FixtureRequest,
) -> AsyncIterator[RoomCliGroup]:
    async for group in _room_cli_group_fixture(
        profile=profile,
        worker_tag=worker_tag,
        binaries=binaries,
        actor_names=ROOM_THREE_ACTORS,
        request=request,
    ):
        yield group


@pytest_asyncio.fixture
async def room_cli_four(
    profile: NetworkProfile,
    worker_tag: str,
    binaries: dict[str, str],
    request: pytest.FixtureRequest,
) -> AsyncIterator[RoomCliGroup]:
    async for group in _room_cli_group_fixture(
        profile=profile,
        worker_tag=worker_tag,
        binaries=binaries,
        actor_names=ROOM_FOUR_ACTORS,
        request=request,
    ):
        yield group


@pytest_asyncio.fixture
async def room_cli_twenty(
    profile: NetworkProfile,
    worker_tag: str,
    binaries: dict[str, str],
    request: pytest.FixtureRequest,
) -> AsyncIterator[RoomCliGroup]:
    async for group in _room_cli_group_fixture(
        profile=profile,
        worker_tag=worker_tag,
        binaries=binaries,
        actor_names=ROOM_TWENTY_ACTORS,
        request=request,
    ):
        yield group
