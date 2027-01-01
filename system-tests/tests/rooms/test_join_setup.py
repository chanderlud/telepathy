"""A join that is still setting up can be ended."""

from __future__ import annotations

import asyncio
import uuid

import pytest

from harness.clients.messages import room_peer_from_state, send_ok, wait_for_message_since
from harness.clients.rooms import (
    RoomCliGroup,
    dispatch_join,
    join_room_from_actor,
    room_with_bob_and_carol,
    wait_for_room_mesh_connected,
)
from harness.clients.stalls import arm_stall, is_callback_stalled, release_stall, wait_for_stall
from harness.clients.teardown import (
    aim_after_manager_teardown,
    expect_clean_exit,
    expect_teardown_ack,
    release_stall_during_shutdown,
    start_teardown,
)
from harness.network_profiles import NETWORK_PROFILES
from harness.topology import NetworkProfile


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
    members, remaining = await room_with_bob_and_carol(room_cli_three)

    join_index = len(alice.stdout_lines())
    await arm_stall(alice, "alice", "audio_input_sample_rate")
    await dispatch_join(alice, members)
    await wait_for_stall(alice, join_index, "audio_input_sample_rate", timeout=15.0)

    await send_ok(alice, "alice", {"cmd": "end_call", "args": {}}, timeout=15.0)
    peer_indexes = {name: len(actor.stdout_lines()) for name, actor in remaining.items()}
    await release_stall(alice, "alice", "audio_input_sample_rate")
    await wait_for_message_since(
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
                if room_peer_from_state(message, kind) == alice_peer_id:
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
        if room_peer_from_state(message, "RoomJoin") is not None
    ]
    assert not alice_joins, f"alice joined room peers after end_call: {alice_joins}"

    await join_room_from_actor("alice", alice, members)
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
    members, remaining = await room_with_bob_and_carol(room_cli_three)

    join_index = len(alice.stdout_lines())
    await arm_stall(alice, "alice", "audio_input_open")
    await dispatch_join(alice, members)
    await wait_for_stall(alice, join_index, "audio_input_open", timeout=15.0)

    teardown_index = len(alice.stdout_lines())
    shutdown = start_teardown(alice, {"cmd": "shutdown"})
    await aim_after_manager_teardown(alice, teardown_index)
    await release_stall_during_shutdown(alice, "alice", "audio_input_open", shutdown)
    await expect_teardown_ack(
        shutdown,
        "alice",
        "shutdown",
        finding="room_controller-3",
        situation="after the room controller parked in setup_input was released",
    )
    await expect_clean_exit(alice, "alice")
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
    members, _remaining = await room_with_bob_and_carol(room_cli_three)
    cancelled_id = f"join-cancelled-{uuid.uuid4()}"
    retry_id = f"join-retry-{uuid.uuid4()}"

    join_index = len(alice.stdout_lines())
    await arm_stall(alice, "alice", "audio_input_sample_rate")
    await arm_stall(alice, "alice", "audio_input_open")
    await send_ok(
        alice,
        "alice",
        {"id": cancelled_id, "cmd": "join_room", "args": {"members": members, "wait": False}},
    )
    await wait_for_stall(alice, join_index, "audio_input_sample_rate", timeout=15.0)
    await send_ok(
        alice, "alice", {"cmd": "cancel_join", "args": {"request_id": cancelled_id}}
    )

    orphan_index = len(alice.stdout_lines())
    await release_stall(alice, "alice", "audio_input_sample_rate")
    # An orphaned controller parks here and owns the slot. The slot may also be released
    # without opening the input, so this is only observed.
    try:
        await wait_for_stall(alice, orphan_index, "audio_input_open", timeout=5.0)
        orphan_parked = True
    except AssertionError:
        orphan_parked = False

    retry_index = len(alice.stdout_lines())
    await send_ok(
        alice,
        "alice",
        {"id": retry_id, "cmd": "join_room", "args": {"members": members, "wait": False}},
    )
    # The retry either fails at once (slot leaked) or claims the slot and
    # reaches its own input open, which is still stalled.
    outcome = await wait_for_message_since(
        alice,
        retry_index,
        lambda message: (
            message.get("type") == "join_room_result"
            and message.get("request_id") == retry_id
        )
        or is_callback_stalled(message, "audio_input_open"),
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

    await release_stall(alice, "alice", "audio_input_open")
    result = await wait_for_message_since(
        alice,
        retry_index,
        lambda message: message.get("type") == "join_room_result"
        and message.get("request_id") == retry_id,
        timeout=30.0,
        description="retry join_room_result",
    )
    assert result.get("ok") is True, f"alice retry join_room failed: {result}"
    await wait_for_room_mesh_connected(actors, timeout=120.0)
