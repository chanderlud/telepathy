"""What the callee is shown, and how a prompt ends."""

from __future__ import annotations

import asyncio
import base64

import pytest

from harness.clients.identity import Identity, set_identity_on_actor
from harness.clients.messages import (
    is_call_state,
    is_session_status,
    send_ok,
    wait_for_message_since,
)
from harness.clients.rooms import RoomCliGroup
from harness.clients.scenarios import SCENARIOS_ROOT, run_scenario
from harness.clients.sessions import add_contact, connect_pair_sessions
from harness.network_profiles import NETWORK_PROFILES
from harness.process import CliProcess
from harness.topology import NetworkProfile, TopologyManager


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
    await connect_pair_sessions(alice, bob)
    sound = SCENARIOS_ROOT.parents[1] / "assets" / "sounds" / "mute.sea"
    ringtone = base64.b64encode(sound.read_bytes()).decode("ascii")

    async def bob_is_shown_a_ringtone() -> bool:
        since = len(bob.stdout_lines())
        await send_ok(alice, "alice", {"cmd": "start_call", "args": {"contact_id": "bob"}})
        prompt = await wait_for_message_since(
            bob,
            since,
            lambda message: message.get("type") == "accept_call_prompt",
            timeout=20.0,
            description="bob's prompt",
        )
        await send_ok(alice, "alice", {"cmd": "end_call", "args": {}})
        await wait_for_message_since(
            bob,
            since,
            lambda message: message.get("type") == "accept_call_canceled",
            timeout=20.0,
            description="the end of bob's prompt",
        )
        return prompt["has_ringtone"]

    async def alice_sends(data: str | None) -> None:
        await send_ok(alice, "alice", {"cmd": "set_custom_ringtone", "args": {"data_b64": data}})

    async def bob_plays_custom_ringtones(value: bool) -> None:
        command = {"cmd": "set_play_custom_ringtones", "args": {"value": value}}
        await send_ok(bob, "bob", command)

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

    await add_contact(alice, "bob", bob_peer_id)
    await add_contact(bob, "alice", alice_peer_id)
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
    await set_identity_on_actor(alice, alice_identity)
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

    await add_contact(alice, "bob", bob_peer_id)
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
        alice.expect_event(lambda event: is_call_state(event, "Connected"), timeout=20.0),
        bob.expect_event(lambda event: is_call_state(event, "Connected"), timeout=20.0),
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

    await add_contact(alice, "bob", bob_peer_id)
    await add_contact(bob, "alice", alice_peer_id)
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
    await set_identity_on_actor(alice, alice_identity)
    restart_manager_response = await alice.send({"cmd": "start_manager", "args": {}})
    assert restart_manager_response.get("ok") is True, (
        f"start_manager after crash failed: {restart_manager_response}"
    )

    await bob.expect_event(
        lambda event: event.get("type") == "accept_call_canceled"
        and event.get("request_id") == original_request_id,
        timeout=30.0,
    )
    await add_contact(alice, "bob", bob_peer_id)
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
    await run_scenario("call_hello_ack_timeout.yaml", cli_pair)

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
        add_contact(alice, "bob", peers["bob"]),
        add_contact(bob, "alice", peers["alice"]),
        add_contact(bob, "carol", peers["carol"]),
        add_contact(carol, "bob", peers["bob"]),
    )
    indexes = {name: len(actor.stdout_lines()) for name, actor in actors.items()}
    await asyncio.gather(
        send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}}),
        send_ok(bob, "bob", {"cmd": "start_session", "args": {"contact_id": "carol"}}),
    )
    for owner, peer in (("alice", "bob"), ("bob", "alice"), ("bob", "carol"), ("carol", "bob")):
        await wait_for_message_since(
            actors[owner],
            indexes[owner],
            lambda message, peer=peer: is_session_status(message, peers[peer], "Connected"),
            timeout=45.0,
            description=f"{owner} session to {peer} Connected",
        )

    await send_ok(
        bob, "bob", {"cmd": "crash_accept_prompt", "args": {"contact_id": "alice"}}
    )
    loop = asyncio.get_running_loop()
    alice_index = len(alice.stdout_lines())
    bob_index = len(bob.stdout_lines())
    started = loop.time()
    await send_ok(alice, "alice", {"cmd": "start_call", "args": {"contact_id": "bob"}})
    await wait_for_message_since(
        bob,
        bob_index,
        lambda message: message.get("type") == "callback_crashed",
        timeout=20.0,
        description="bob's accept prompt crashed",
    )
    # Promptness is asserted last, so that a leaked slot fails the test first.
    await wait_for_message_since(
        alice,
        alice_index,
        lambda message: is_call_state(message, "CallEnded"),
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
    prompt = await wait_for_message_since(
        carol,
        carol_index,
        lambda message: message.get("type") == "accept_call_prompt"
        and message.get("contact_id") == "bob",
        timeout=20.0,
        description="carol accept_call_prompt for bob's call",
    )
    await send_ok(
        carol,
        "carol",
        {"cmd": "accept_call", "args": {"request_id": prompt.get("request_id"), "accept": True}},
    )
    await asyncio.gather(
        wait_for_message_since(
            carol,
            carol_index,
            lambda message: is_call_state(message, "Connected"),
            timeout=20.0,
            description="carol Connected on bob's call",
        ),
        wait_for_message_since(
            bob,
            bob_index,
            lambda message: is_call_state(message, "Connected"),
            timeout=20.0,
            description="bob Connected on his call to carol",
        ),
    )

    assert caller_ended_after < 5.0, (
        f"alice waited {caller_ended_after:.1f}s for her call to end after bob's "
        "prompt crashed; the crashed prompt must reject the call instead of "
        "leaving the caller to her 10 s hello timeout (call_negotiation-3)"
    )
