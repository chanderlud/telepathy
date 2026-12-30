"""Clients come online and connect to their contacts."""

from __future__ import annotations

import asyncio

import pytest

from harness.clients.identity import Identity, generate_identity, set_identity_on_actor
from harness.clients.messages import (
    assert_ack_error_contains,
    has_error_event,
    is_session_status,
    manager_state_from_event,
    name_of_status,
    send_ok,
    wait_for_message_since,
)
from harness.clients.scenarios import run_scenario
from harness.clients.sessions import connect_pair_sessions
from harness.network_profiles import NETWORK_PROFILES
from harness.process import CliProcess
from harness.topology import NetworkProfile, TopologyManager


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
    await connect_pair_sessions(alice, bob)

    stopped_at = len(bob.stdout_lines())
    await send_ok(alice, "alice", {"cmd": "stop_session", "args": {"contact_id": "bob"}})
    await wait_for_message_since(
        bob,
        stopped_at,
        lambda message: is_session_status(message, alice_peer_id, "Inactive"),
        timeout=20.0,
        description="bob's session to alice Inactive",
    )
    refused = await alice.send({"cmd": "start_call", "args": {"contact_id": "bob"}})
    assert_ack_error_contains(refused, "No session found for contact")

    started_at = (len(alice.stdout_lines()), len(bob.stdout_lines()))
    await send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}})
    await asyncio.gather(
        wait_for_message_since(
            alice,
            started_at[0],
            lambda message: is_session_status(message, bob_peer_id, "Connected"),
            timeout=45.0,
            description="alice's session to bob Connected again",
        ),
        wait_for_message_since(
            bob,
            started_at[1],
            lambda message: is_session_status(message, alice_peer_id, "Connected"),
            timeout=45.0,
            description="bob's session to alice Connected again",
        ),
    )
    await send_ok(alice, "alice", {"cmd": "start_call", "args": {"contact_id": "bob"}})
    await wait_for_message_since(
        bob,
        started_at[1],
        lambda message: message.get("type") == "accept_call_prompt",
        timeout=20.0,
        description="bob's prompt after the new session",
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_smoke_ready(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await run_scenario("smoke_ready.yaml", cli_pair)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_smoke_session(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await run_scenario("smoke_session.yaml", cli_pair)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_session_one_sided_contact(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await run_scenario("session_one_sided_contact.yaml", cli_pair)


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

    def _is_connected_event(event: dict) -> bool:
        if event.get("type") != "session_status":
            return False
        return name_of_status(event.get("status")) == "Connected"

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
        and name_of_status(event.get("status")) in {"Connecting", "Connected"},
        timeout=10.0,
    )
    assert name_of_status(alice_connecting.get("status")) in {"Connecting", "Connected"}

    alice_stdout_before_restart = len(alice.stdout_lines())
    await bob.terminate()
    await asyncio.sleep(2.0)
    await bob.restart()
    bob_identity = getattr(bob, "identity", None)
    if not isinstance(bob_identity, Identity):
        raise AssertionError("bob identity missing before restart")
    await set_identity_on_actor(bob, bob_identity)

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
    assert name_of_status(bob_session.get("status")) == "Connected"

    alice_connected = await alice.expect_event(_is_connected_event, timeout=30.0)
    assert alice_connected.get("peer") == bob.identity_peer_id

    def _session_statuses(messages: list[dict]) -> list[str]:
        statuses: list[str] = []
        for message in messages:
            if message.get("kind") != "event" or message.get("type") != "session_status":
                continue
            status_name = name_of_status(message.get("status"))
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

    assert not has_error_event(alice_after_restart)
    assert not has_error_event(bob_after_restart)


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
        relay_url=topology.relay_url,
        pkarr_relay=topology.pkarr_relay,
    )

    try:
        await actor.start()
        await set_identity_on_actor(actor, generate_identity())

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
            lambda event: manager_state_from_event(event) == "Active",
            timeout=30.0,
        )
    finally:
        await actor.terminate()
