"""Rooms of several CLIs."""

from __future__ import annotations

import asyncio
from dataclasses import dataclass

from harness.clients.messages import (
    error_events,
    latest_session_statuses,
    room_peer_from_state,
    send_ok,
)
from harness.clients.sessions import add_all_contacts
from harness.process import CliProcess
from harness.topology import TopologyManager


@dataclass(frozen=True)
class RoomCliGroup:
    actors: dict[str, CliProcess]
    topology: TopologyManager


def _settled_room_members(messages: list[dict]) -> set[str]:
    members: set[str] = set()
    for message in messages:
        joined = room_peer_from_state(message, "RoomJoin")
        if joined is not None:
            members.add(joined)
            continue
        left = room_peer_from_state(message, "RoomLeave")
        if left is not None:
            members.discard(left)
    return members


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
        if errors := error_events(messages):
            missing.append(f"{name}: emitted error events {errors}")

        statuses = latest_session_statuses(messages)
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


def room_member_peer_ids(actors: dict[str, CliProcess]) -> list[str]:
    members = sorted(
        peer_id
        for actor in actors.values()
        if isinstance((peer_id := actor.identity_peer_id), str)
    )
    if len(members) != len(actors):
        raise AssertionError("cannot build room members before all actors have identities")
    return members


async def join_room_from_all(actors: dict[str, CliProcess], *, timeout: float = 60.0) -> None:
    members = room_member_peer_ids(actors)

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


async def join_room_from_actor(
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


async def room_with_bob_and_carol(group: RoomCliGroup) -> tuple[list[str], dict[str, CliProcess]]:
    actors = group.actors
    members = room_member_peer_ids(actors)
    await add_all_contacts(actors)
    remaining = {name: actor for name, actor in actors.items() if name != "alice"}
    await asyncio.gather(
        *(join_room_from_actor(name, actor, members) for name, actor in remaining.items())
    )
    await wait_for_room_mesh_connected(remaining, timeout=120.0)
    return members, remaining


async def dispatch_join(alice: CliProcess, members: list[str]) -> None:
    await send_ok(
        alice, "alice", {"cmd": "join_room", "args": {"members": members, "wait": False}}
    )
