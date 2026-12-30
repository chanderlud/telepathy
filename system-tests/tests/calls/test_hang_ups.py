"""A hang-up ends the call for both, whenever it comes."""

from __future__ import annotations

import asyncio

import pytest

from harness.clients.calls import call_and_wait_connected_since
from harness.clients.messages import (
    is_call_state,
    is_session_status,
    manager_state_from_event,
    send_ok,
    wait_for_message_since,
    wait_for_stderr_since,
)
from harness.clients.scenarios import run_scenario
from harness.clients.sessions import add_contact, connect_pair_sessions
from harness.clients.stalls import arm_stall, release_stall, wait_for_stall
from harness.clients.teardown import expect_teardown_ack, start_teardown
from harness.network_profiles import NETWORK_PROFILES
from harness.process import CliProcess
from harness.topology import NetworkProfile, TopologyManager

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


async def _double_hang_up(alice: CliProcess, bob: CliProcess, offset: float | None) -> None:
    end_call = {"cmd": "end_call", "args": {}}
    if offset is None:
        await asyncio.gather(
            send_ok(alice, "alice", end_call, timeout=15.0),
            send_ok(bob, "bob", end_call, timeout=15.0),
        )
        return

    stderr_index = len(alice.stderr_lines())
    bob_hang_up = asyncio.create_task(send_ok(bob, "bob", end_call, timeout=15.0))
    # Aiming only: hang up even without the log line. No assertion depends on it.
    await wait_for_stderr_since(alice, stderr_index, CALL_CONTROLLER_EXIT_LOG, timeout=5.0)
    if offset > 0:
        await asyncio.sleep(offset)
    await send_ok(alice, "alice", end_call, timeout=15.0)
    await bob_hang_up


def _assert_call_not_ended(actor_name: str, actor: CliProcess, start_index: int) -> None:
    """Ignores the CallEnded of an earlier call, which can arrive during this one."""
    messages = actor.stdout_lines()[start_index:]
    connected = next(message for message in messages if is_call_state(message, "Connected"))
    ended = [
        message
        for message in messages
        if message.get("kind") == "event"
        and is_call_state(message, "CallEnded")
        and message.get("call_id") == connected["call_id"]
    ]
    assert not ended, f"{actor_name} call ended without a hang-up: {ended}"


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_call_end_while_ringing_then_call(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """call_negotiation-2: a callee hang-up while ringing must not kill the next call."""
    _ = topology, profile
    await run_scenario("call_end_while_ringing_then_call.yaml", cli_pair)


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
    await connect_pair_sessions(alice, bob)

    for round_index, offset in enumerate(DOUBLE_HANG_UP_OFFSETS):
        await call_and_wait_connected_since(alice, bob, label=f"call {round_index}")
        await _double_hang_up(alice, bob, offset)

    alice_index, bob_index = await call_and_wait_connected_since(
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
    await add_contact(winner_cli, loser_name, loser_cli.identity_peer_id)
    await add_contact(loser_cli, winner_name, winner_cli.identity_peer_id)
    await arm_stall(winner_cli, winner_name, "session_connecting", loser_name)
    start = {"cmd": "start_session", "args": {"contact_id": loser_name}}
    await send_ok(winner_cli, winner_name, start)
    await wait_for_stall(winner_cli, winner_index, "session_connecting", loser_name)
    start = {"cmd": "start_session", "args": {"contact_id": winner_name}}
    await send_ok(loser_cli, loser_name, start)
    for name, actor, index, peer in (
        (winner_name, winner_cli, winner_index, loser_cli),
        (loser_name, loser_cli, loser_index, winner_cli),
    ):
        await wait_for_message_since(
            actor,
            index,
            lambda message, peer=peer: is_session_status(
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
    await send_ok(
        caller, caller_name, {"cmd": "start_call", "args": {"contact_id": callee_name}}
    )
    prompt = await wait_for_message_since(
        callee,
        callee_index,
        lambda message: message.get("type") == "accept_call_prompt",
        timeout=20.0,
        description="the callee rings",
    )
    rings_since = asyncio.get_running_loop().time()

    await topology.cut(caller.namespace)
    await send_ok(caller, caller_name, {"cmd": "end_call", "args": {}})
    await release_stall(caller, caller_name, "session_connecting")
    await asyncio.sleep(1.0)
    await topology.restore(caller.namespace)

    await wait_for_message_since(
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
    await call_and_wait_connected_since(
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
    await connect_pair_sessions(cli_pair["alice"], cli_pair["bob"])
    loop = asyncio.get_running_loop()
    # The app pauses a caller that gives up on more calls in a row.
    for round_index in range(3):
        callee_index = len(callee.stdout_lines())
        await send_ok(
            caller, caller_name, {"cmd": "start_call", "args": {"contact_id": callee_name}}
        )
        prompt = await wait_for_message_since(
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
        await send_ok(caller, caller_name, {"cmd": "end_call", "args": {}})
        caller_index = len(caller.stdout_lines())
        restart = start_teardown(caller, {"cmd": "restart_manager", "args": {}})
        # The next manager starts once the previous one has closed its endpoint.
        await wait_for_message_since(
            caller,
            caller_index,
            lambda message: manager_state_from_event(message) == "Starting",
            timeout=10.0,
            description=f"the caller's next manager starts in round {round_index}",
        )
        await topology.allow_tcp(caller.namespace)
        await topology.restore(caller.namespace)
        await expect_teardown_ack(
            restart,
            caller_name,
            "restart_manager",
            finding="FIX-13",
            situation=f"in round {round_index}",
        )

        await wait_for_message_since(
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
        send_ok(
            staying, staying_name, {"cmd": "start_call", "args": {"contact_id": leaving_name}}
        ),
        send_ok(
            leaving, leaving_name, {"cmd": "start_call", "args": {"contact_id": staying_name}}
        ),
    )
    await release_stall(staying, staying_name, "session_connecting")
    await asyncio.sleep(hang_up_after)
    leaving_index = len(leaving.stdout_lines())
    await send_ok(leaving, leaving_name, {"cmd": "end_call", "args": {}})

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
            if message.get("kind") == "event" and is_call_state(message, "CallEnded"):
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
        await send_ok(leaving, leaving_name, {"cmd": "accept_call", "args": accept})
        for name, actor, index in (
            (staying_name, staying, staying_index),
            (leaving_name, leaving, leaving_index),
        ):
            await wait_for_message_since(
                actor,
                index,
                lambda message: is_call_state(message, "Connected"),
                timeout=20.0,
                description=f"{name} connects the call that goes on",
            )
