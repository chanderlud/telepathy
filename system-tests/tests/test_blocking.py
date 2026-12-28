"""A blocked peer cannot reach the user directly or through a shared room."""

from __future__ import annotations

import asyncio
import json

import pytest

from harness.process import CliProcess
from harness.topology import NetworkProfile, TopologyManager

from .test_scenarios import (
    NETWORK_PROFILES,
    Identity,
    RoomCliGroup,
    _add_contact,
    _arm_stall,
    _assert_ack_error_contains,
    _call_and_wait_connected_since,
    _call_state_name,
    _connect_pair_sessions,
    _dispatch_join,
    _expect_fresh_session,
    _generate_identity,
    _is_call_state,
    _is_session_status,
    _join_room_from_all,
    _latest_session_statuses,
    _manager_state_from_event,
    _release_stall,
    _room_member_peer_ids,
    _room_peer_from_state,
    _room_with_bob_and_carol,
    _send_ok,
    _wait_for_message_since,
    _wait_for_stall,
    _wait_for_stderr_since,
    cli_pair,
    room_cli_three,
    topology,
    wait_for_pkarr_published,
    wait_for_relay_ready,
    wait_for_room_mesh_connected,
)

__all__ = [
    "test_block_ends_a_call",
    "test_block_ends_a_ringing_call",
    "test_block_holds_after_a_restart_and_a_profile_switch",
    "test_block_leaves_a_shared_room",
    "test_block_stops_a_room_join",
]

CLEAN = pytest.mark.parametrize(
    "profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name
)


def _peer_id(actor: CliProcess) -> str:
    assert isinstance(actor.identity_peer_id, str)
    return actor.identity_peer_id


async def _block_bob(alice: CliProcess, bob: CliProcess) -> None:
    await _send_ok(
        alice, "alice", {"cmd": "block_peer", "args": {"peer_id": _peer_id(bob)}}
    )


async def _use_profile(
    alice: CliProcess, identity: Identity, blocked: list[str]
) -> None:
    await _send_ok(
        alice,
        "alice",
        {
            "cmd": "set_identity",
            "args": {"key_b64": identity.secret_key_b64, "blocked": blocked},
        },
    )
    alice.identity_peer_id = identity.peer_id_hex


async def _switch_profile(
    alice: CliProcess,
    identity: Identity,
    blocked: list[str],
    topology: TopologyManager,
) -> None:
    index = len(alice.stdout_lines())
    await _use_profile(alice, identity, blocked)
    await _wait_for_message_since(
        alice,
        index,
        lambda message: _manager_state_from_event(message) == "Active",
        timeout=30.0,
        description="alice online with the other profile",
    )
    await wait_for_pkarr_published([(alice, alice.namespace)], topology, timeout=30.0)


def _is_bob_reaching_alice(message: dict, bob_peer_id: str) -> bool:
    return (
        message.get("type") in ("accept_call_prompt", "message_received")
        or _is_session_status(message, bob_peer_id, "Connected")
        or _room_peer_from_state(message, "RoomJoin") == bob_peer_id
    )


async def _expect_bob_kept_out(alice: CliProcess, bob: CliProcess) -> None:
    """Bob still has alice as a contact. He dials, calls and waits in a shared room."""
    # Until bob sees the old session go, he does not dial again.
    deadline = asyncio.get_running_loop().time() + 30.0
    while _latest_session_statuses(bob.stdout_lines()).get(_peer_id(alice)) == "Connected":
        assert asyncio.get_running_loop().time() < deadline, "bob keeps his session"
        await asyncio.sleep(0.05)
    index = len(alice.stdout_lines())
    stderr_index = len(alice.stderr_lines())
    await _send_ok(
        bob, "bob", {"cmd": "start_session", "args": {"contact_id": "alice"}}
    )
    assert await _wait_for_stderr_since(
        alice, stderr_index, "unknown_peer_connected", timeout=45.0
    ), "alice never turned bob away"
    # Whether a call to a closing session starts does not matter. It must not ring.
    await bob.send({"cmd": "start_call", "args": {"contact_id": "alice"}})
    await _send_ok(bob, "bob", {"cmd": "end_call", "args": {}})

    room = sorted([_peer_id(alice), _peer_id(bob)])
    await _send_ok(bob, "bob", {"cmd": "join_room", "args": {"members": room}})
    refused = await alice.send({"cmd": "join_room", "args": {"members": room}})
    _assert_ack_error_contains(refused, _peer_id(bob))
    # Longer than a dial needs to land.
    await asyncio.sleep(5.0)
    await _send_ok(bob, "bob", {"cmd": "end_call", "args": {}})

    reached = [
        message
        for message in alice.stdout_lines()[index:]
        if _is_bob_reaching_alice(message, _peer_id(bob))
    ]
    assert not reached, f"bob reached alice, who blocked him: {json.dumps(reached)}"


async def _expect_call_ended(actor: CliProcess, name: str, index: int) -> None:
    await _wait_for_message_since(
        actor,
        index,
        lambda message: _is_call_state(message, "CallEnded"),
        timeout=30.0,
        description=f"{name} call_state CallEnded",
    )


@pytest.mark.asyncio
@CLEAN
async def test_block_holds_after_a_restart_and_a_profile_switch(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = profile
    alice, bob = cli_pair["alice"], cli_pair["bob"]
    work = getattr(alice, "identity")
    assert isinstance(work, Identity)
    await _connect_pair_sessions(alice, bob)

    await _block_bob(alice, bob)
    await _expect_bob_kept_out(alice, bob)

    await alice.restart()
    await _use_profile(alice, work, [_peer_id(bob)])
    await _send_ok(alice, "alice", {"cmd": "start_manager", "args": {}})
    await wait_for_relay_ready(alice)
    await wait_for_pkarr_published([(alice, alice.namespace)], topology, timeout=30.0)
    await _expect_bob_kept_out(alice, bob)

    home = _generate_identity()
    await _switch_profile(alice, home, [], topology)
    await _add_contact(alice, "bob", _peer_id(bob))
    await _add_contact(bob, "alice-home", home.peer_id_hex)
    await _expect_fresh_session(alice, bob, home.peer_id_hex, _peer_id(bob))

    await _switch_profile(alice, work, [_peer_id(bob)], topology)
    await _expect_bob_kept_out(alice, bob)


@pytest.mark.asyncio
@CLEAN
async def test_block_ends_a_ringing_call(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    alice, bob = cli_pair["alice"], cli_pair["bob"]
    await _connect_pair_sessions(alice, bob)
    alice_index, bob_index = len(alice.stdout_lines()), len(bob.stdout_lines())
    await _send_ok(bob, "bob", {"cmd": "start_call", "args": {"contact_id": "alice"}})
    prompt = await _wait_for_message_since(
        alice,
        alice_index,
        lambda message: message.get("type") == "accept_call_prompt",
        timeout=20.0,
        description="alice accept_call_prompt",
    )

    await _block_bob(alice, bob)

    answer = await alice.send(
        {
            "cmd": "accept_call",
            "args": {"request_id": prompt.get("request_id"), "accept": True},
        }
    )
    _assert_ack_error_contains(answer, "already closed")
    await _expect_call_ended(bob, "bob", bob_index)
    await _expect_bob_kept_out(alice, bob)


@pytest.mark.asyncio
@CLEAN
async def test_block_ends_a_call(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    alice, bob = cli_pair["alice"], cli_pair["bob"]
    await _connect_pair_sessions(alice, bob)
    _, bob_index = await _call_and_wait_connected_since(alice, bob, label="the call")

    await _block_bob(alice, bob)

    await _expect_call_ended(bob, "bob", bob_index)
    await _expect_bob_kept_out(alice, bob)


@pytest.mark.asyncio
@CLEAN
async def test_block_leaves_a_shared_room(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    """Nobody is a contact, so only the room lets bob in."""
    _ = profile
    actors = room_cli_three.actors
    alice, bob, carol = actors["alice"], actors["bob"], actors["carol"]
    members = _room_member_peer_ids(actors)
    await _join_room_from_all(actors)
    await _wait_for_room_members(actors)

    index = len(alice.stdout_lines())
    await _block_bob(alice, bob)

    await _wait_for_room_members({"bob": bob, "carol": carol})
    refused = await alice.send({"cmd": "join_room", "args": {"members": members}})
    _assert_ack_error_contains(refused, _peer_id(bob))
    without_bob = sorted([_peer_id(alice), _peer_id(carol)])
    await _send_ok(
        alice, "alice", {"cmd": "join_room", "args": {"members": without_bob}}
    )
    await asyncio.sleep(5.0)
    reached = [
        message
        for message in alice.stdout_lines()[index:]
        if _is_bob_reaching_alice(message, _peer_id(bob))
    ]
    assert not reached, f"bob reached alice, who blocked him: {json.dumps(reached)}"


async def _wait_for_room_members(actors: dict[str, CliProcess]) -> None:
    """Waits until each actor's room has exactly the others in it."""

    def members_of(actor: CliProcess) -> set[str]:
        members: set[str] = set()
        for message in actor.stdout_lines():
            if joined := _room_peer_from_state(message, "RoomJoin"):
                members.add(joined)
            if left := _room_peer_from_state(message, "RoomLeave"):
                members.discard(left)
        return members

    everyone = {_peer_id(actor) for actor in actors.values()}
    deadline = asyncio.get_running_loop().time() + 60.0
    while True:
        seen = {name: members_of(actor) for name, actor in actors.items()}
        if all(seen[name] == everyone - {_peer_id(actors[name])} for name in actors):
            return
        assert asyncio.get_running_loop().time() < deadline, f"room members: {seen}"
        await asyncio.sleep(0.1)


@pytest.mark.asyncio
@CLEAN
async def test_block_stops_a_room_join(
    room_cli_three: RoomCliGroup,
    profile: NetworkProfile,
) -> None:
    """The join holds the call slot and waits for the microphone, so it is not a room yet."""
    _ = profile
    actors = room_cli_three.actors
    alice, bob = actors["alice"], actors["bob"]
    members, remaining = await _room_with_bob_and_carol(room_cli_three)
    index = len(alice.stdout_lines())
    await _arm_stall(alice, "alice", "audio_input_sample_rate")
    await _dispatch_join(alice, members)
    await _wait_for_stall(alice, index, "audio_input_sample_rate", timeout=15.0)

    await _block_bob(alice, bob)
    await _release_stall(alice, "alice", "audio_input_sample_rate")

    await _wait_for_message_since(
        alice,
        index,
        lambda message: message.get("type") == "join_room_result",
        timeout=30.0,
        description="alice join_room_result",
    )
    # Long enough for a room alice wrongly published to reach the others.
    await asyncio.sleep(5.0)
    states = [
        _call_state_name(message.get("state"))
        for message in alice.stdout_lines()[index:]
        if message.get("type") == "call_state"
    ]
    assert not states, f"alice entered the room after the block: {states}"
    await wait_for_room_mesh_connected(remaining, timeout=60.0)
    refused = await alice.send({"cmd": "join_room", "args": {"members": members}})
    _assert_ack_error_contains(refused, _peer_id(bob))
