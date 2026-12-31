"""A frontend callback that is parked never holds up a teardown or shutdown."""

from __future__ import annotations

import asyncio

import pytest

from harness.clients.messages import (
    is_session_status,
    manager_state_from_event,
    send_ok,
    wait_for_message_since,
)
from harness.clients.rooms import RoomCliGroup
from harness.clients.scenarios import SCENARIOS_ROOT
from harness.clients.sessions import add_contact, connect_pair_sessions, expect_fresh_session
from harness.clients.stalls import arm_stall, release_stall, wait_for_stall
from harness.clients.teardown import (
    TEARDOWN_ACK_BOUND_SECONDS,
    aim_after_manager_teardown,
    expect_clean_exit,
    expect_teardown_ack,
    release_stall_during_shutdown,
    start_teardown,
)
from harness.network_profiles import NETWORK_PROFILES
from harness.process import CliProcess
from harness.scenario import ScenarioRunner
from harness.topology import NetworkProfile, TopologyManager


async def _add_pair_contacts(alice: CliProcess, bob: CliProcess) -> tuple[str, str]:
    alice_peer_id = alice.identity_peer_id
    bob_peer_id = bob.identity_peer_id
    assert isinstance(alice_peer_id, str) and isinstance(bob_peer_id, str)
    await asyncio.gather(
        add_contact(alice, "bob", bob_peer_id),
        add_contact(bob, "alice", alice_peer_id),
    )
    return alice_peer_id, bob_peer_id


async def _expect_no_ghost_session(
    alice: CliProcess, bob_peer_id: str, finding: str, release_index: int
) -> None:
    # alice's real session connected before the removal, so a later Connected is a ghost.
    # Watch for longer than a dial needs to land.
    await asyncio.sleep(12.0)
    ghosts = [
        message
        for message in alice.stdout_lines()[release_index:]
        if is_session_status(message, bob_peer_id, "Connected")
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
    await connect_pair_sessions(alice, bob)
    alice_peer_id, bob_peer_id = alice.identity_peer_id, bob.identity_peer_id
    assert isinstance(alice_peer_id, str) and isinstance(bob_peer_id, str)

    await arm_stall(alice, "alice", "manager_stopped")
    restart = start_teardown(alice, {"cmd": "restart_manager"})
    await expect_teardown_ack(
        restart,
        "alice",
        "restart_manager",
        finding="state_lifecycle-1",
        situation="while the frontend's Stopped callback was stalled",
    )
    await release_stall(alice, "alice", "manager_stopped")
    await expect_fresh_session(alice, bob, alice_peer_id, bob_peer_id)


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
    await connect_pair_sessions(alice, cli_pair["bob"])

    await arm_stall(alice, "alice", "manager_stopped")
    shutdown = start_teardown(alice, {"cmd": "shutdown"})
    await expect_teardown_ack(
        shutdown,
        "alice",
        "shutdown",
        finding="state_lifecycle-1",
        situation="while the frontend's Stopped callback was stalled",
    )
    await expect_clean_exit(alice, "alice")


async def _park_outgoing_dial(alice: CliProcess) -> None:
    """alice dials bob; the dial parks in her frontend's Connecting callback,
    before it registers for teardown cancellation (manager_dials-1)."""
    index = len(alice.stdout_lines())
    await arm_stall(alice, "alice", "session_connecting", "bob")
    await send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}})
    await wait_for_stall(alice, index, "session_connecting", "bob")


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
    restart = start_teardown(alice, {"cmd": "restart_manager"})
    await aim_after_manager_teardown(alice, teardown_index)
    await release_stall(alice, "alice", "session_connecting")
    await expect_teardown_ack(
        restart,
        "alice",
        "restart_manager",
        finding="manager_dials-1",
        situation="after the dial parked in the Connecting callback was released",
    )
    await expect_fresh_session(alice, bob, alice_peer_id, bob_peer_id)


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
    shutdown = start_teardown(alice, {"cmd": "shutdown"})
    await aim_after_manager_teardown(alice, teardown_index)
    await release_stall_during_shutdown(alice, "alice", "session_connecting", shutdown)
    await expect_teardown_ack(
        shutdown,
        "alice",
        "shutdown",
        finding="manager_dials-1",
        situation="after the dial parked in the Connecting callback was released",
    )
    await expect_clean_exit(alice, "alice")


async def _park_dial_to_carol(alice: CliProcess, carol: CliProcess) -> None:
    _ = carol
    index = len(alice.stdout_lines())
    await arm_stall(alice, "alice", "session_connecting", "carol")
    await send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "carol"}})
    await wait_for_stall(alice, index, "session_connecting", "carol")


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
        add_contact(alice, "bob", bob_peer_id),
        add_contact(alice, "carol", carol_peer_id),
        add_contact(bob, "alice", alice_peer_id),
        add_contact(carol, "alice", alice_peer_id),
    )
    index = len(alice.stdout_lines())
    await send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}})
    await wait_for_message_since(
        alice,
        index,
        lambda message: is_session_status(message, bob_peer_id, "Connected"),
        timeout=45.0,
        description="alice session to bob Connected",
    )
    await park(alice, carol)

    # Removal leaves the manager running, so the ack means that bob is gone while the
    # parked call is still in flight.
    removal_index = len(alice.stdout_lines())
    await send_ok(
        alice,
        "alice",
        {"cmd": "remove_contact", "args": {"id": "bob"}},
        timeout=TEARDOWN_ACK_BOUND_SECONDS,
    )
    release_index = len(alice.stdout_lines())
    await release_stall(alice, "alice", stall_kind)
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
    await wait_for_message_since(
        alice,
        carol_index,
        lambda message: is_session_status(message, carol_peer_id, "Connected"),
        timeout=60.0,
        description=f"alice session to carol Connected after deleting bob ({finding})",
    )
    stops = [
        message
        for message in alice.stdout_lines()[removal_index:]
        if manager_state_from_event(message) == "Stopped"
    ]
    assert not stops, (
        f"deleting bob stopped alice's manager under the parked call ({finding}): {stops}"
    )


async def _run_scenario_or_fail(
    scenario: str,
    actors: dict[str, CliProcess],
    finding: str,
    expectation: str,
) -> None:
    """Runs a scenario, naming the finding when it fails at its final step."""
    runner = ScenarioRunner()
    variables = {
        f"{name}.peer_id": actor.identity_peer_id
        for name, actor in actors.items()
        if isinstance(actor.identity_peer_id, str)
    }
    try:
        await runner.run(
            runner.load(SCENARIOS_ROOT / scenario), actors, initial_variables=variables
        )
    except AssertionError as error:
        pytest.fail(f"BUG {finding}: {expectation}: {error}", pytrace=False)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_race_audit_shutdown_acked_while_call_ended_callback_is_parked(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """session-3 (room-media-1 on the room path): a parked CallEnded pins shutdown."""
    _ = topology, profile
    await _run_scenario_or_fail(
        "shutdown_acked_while_call_ended_callback_is_parked.yaml",
        cli_pair,
        "session-3",
        "shutdown() was not acknowledged while the terminal CallEnded delivery was "
        "parked; the manager drain joins the session worker that awaits the callback",
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_race_audit_call_teardown_not_pinned_by_parked_statistics_post(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """call-video-1: a parked statistics post holds the whole call teardown."""
    _ = topology, profile
    await _run_scenario_or_fail(
        "call_teardown_not_pinned_by_parked_statistics_post.yaml",
        cli_pair,
        "call-video-1",
        "the call's teardown waited on a parked statistics post, so CallEnded and the "
        "shutdown ack did not arrive",
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_race_audit_call_controller_not_pinned_by_parked_chat_delivery(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """call-video-2-1: a parked chat delivery freezes the call controller."""
    _ = topology, profile
    await _run_scenario_or_fail(
        "call_controller_not_pinned_by_parked_chat_delivery.yaml",
        cli_pair,
        "call-video-2-1",
        "the call controller waited on a parked chat delivery, so the peer's hang-up was "
        "never read and CallEnded and the shutdown ack did not arrive",
    )
