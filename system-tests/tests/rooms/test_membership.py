"""Every member of a room is connected to the others, also after one leaves or crashes."""

from __future__ import annotations

import asyncio

import pytest

from harness.clients.calls import collect_statistics_window, max_stat_value
from harness.clients.identity import Identity, set_identity_on_actor, wait_for_pkarr_published
from harness.clients.messages import (
    assert_ack_error_contains,
    has_error_event,
    room_peer_from_state,
    send_ok,
    wait_for_message_since,
    wait_for_relay_ready,
)
from harness.clients.rooms import (
    RoomCliGroup,
    join_room_from_actor,
    join_room_from_all,
    room_member_peer_ids,
    wait_for_room_mesh_connected,
)
from harness.clients.scenarios import run_scenario
from harness.clients.sessions import add_all_contacts, add_contact, connect_pair_sessions
from harness.network_profiles import NETWORK_PROFILES
from harness.process import CliProcess
from harness.topology import NetworkProfile, TopologyManager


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
            tasks.append(add_contact(owner, contact_name, peer_id))
    await asyncio.gather(*tasks)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_room_three_all_contacts_full_mesh(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile, room_cli_three.topology
    await run_scenario("room_three_all_contacts.yaml", room_cli_three.actors)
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
    await join_room_from_all(room_cli_twenty.actors, timeout=90.0)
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
    await run_scenario("room_four_mixed_contacts.yaml", room_cli_four.actors)
    await wait_for_room_mesh_connected(room_cli_four.actors, timeout=120.0)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_call_timeout_then_room_join_full_mesh(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile, room_cli_three.topology
    await run_scenario("call_timeout_then_room_join.yaml", room_cli_three.actors)
    await wait_for_room_mesh_connected(room_cli_three.actors, timeout=120.0)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_end_releases_call_slot_for_rejoin(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile, room_cli_three.topology
    actors = room_cli_three.actors
    members = room_member_peer_ids(actors)

    await add_all_contacts(actors)
    await join_room_from_all(actors, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)

    duplicate_response = await actors["alice"].send(
        {"cmd": "join_room", "args": {"members": members}}
    )
    assert_ack_error_contains(duplicate_response, "A call is already active")

    await asyncio.gather(
        *(actor.send({"cmd": "end_call", "args": {}}) for actor in actors.values())
    )
    await asyncio.sleep(1.0)

    await join_room_from_all(actors, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_peer_leave_and_rejoin(
    room_cli_four: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile, room_cli_four.topology
    actors = room_cli_four.actors
    members = room_member_peer_ids(actors)

    await add_all_contacts(actors)
    await join_room_from_all(actors, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)

    leaving = actors["carol"]
    leave_response = await leaving.send({"cmd": "end_call", "args": {}})
    assert leave_response.get("ok") is True, f"carol end_call failed: {leave_response}"

    remaining = {name: actor for name, actor in actors.items() if name != "carol"}
    await wait_for_room_mesh_connected(remaining, timeout=120.0)

    await join_room_from_actor("carol", leaving, members, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)
    assert not has_error_event(leaving.stdout_lines())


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
    members = room_member_peer_ids(cli_pair)
    await connect_pair_sessions(alice, bob)
    await send_ok(alice, "alice", {"cmd": "set_muted", "args": {"value": True}})
    await join_room_from_all(cli_pair)

    async def alice_sees(state: str, since: int) -> None:
        await wait_for_message_since(
            alice,
            since,
            lambda message: room_peer_from_state(message, state) == bob_peer_id,
            timeout=30.0,
            description=f"alice {state} of bob",
        )

    await alice_sees("RoomJoin", 0)
    left_at = len(alice.stdout_lines())
    await send_ok(bob, "bob", {"cmd": "end_call", "args": {}})
    await alice_sees("RoomLeave", left_at)
    await join_room_from_actor("bob", bob, members)
    await alice_sees("RoomJoin", left_at)

    await send_ok(alice, "alice", {"cmd": "set_muted", "args": {"value": False}})

    stats = await collect_statistics_window(bob, duration=4.0)
    assert max_stat_value(stats, "output_level") > 0.0, f"bob hears nothing: {stats}"


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_peer_hard_crash_relaunch_and_rejoin(
    room_cli_four: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    _ = profile
    actors = room_cli_four.actors

    await add_all_contacts(actors)
    await join_room_from_all(actors, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)

    crashed = actors["dave"]
    crashed_identity = getattr(crashed, "identity", None)
    if not isinstance(crashed_identity, Identity):
        raise AssertionError("dave identity missing before crash")

    await crashed.crash()
    remaining = {name: actor for name, actor in actors.items() if name != "dave"}
    await wait_for_room_mesh_connected(remaining, timeout=120.0)

    await crashed.restart()
    await set_identity_on_actor(crashed, crashed_identity)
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
        *(add_contact(actor, "dave", dave_peer_id) for actor in remaining.values())
    )
    await add_all_contacts({"dave": crashed, **remaining})

    members = room_member_peer_ids(actors)
    await join_room_from_actor("dave", crashed, members, timeout=60.0)
    await wait_for_room_mesh_connected(actors, timeout=120.0)
