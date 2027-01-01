"""The audio of a call and what the CLI reports about it."""

from __future__ import annotations

import asyncio

import pytest

from harness.clients.calls import (
    call_and_wait_connected_since,
    collect_statistics_window,
    max_stat_value,
)
from harness.clients.messages import is_call_state, name_of_status, send_ok, wait_for_message_since
from harness.clients.scenarios import run_scenario
from harness.clients.sessions import add_contact, connect_pair_sessions
from harness.network_profiles import NETWORK_PROFILES
from harness.process import CliProcess
from harness.topology import NetworkProfile, TopologyManager

REPEATED_CALL_PROFILE = NetworkProfile(
    name="repeated_call_moderate_delay_zero_loss",
    delay_ms=300,
    jitter_ms=0,
    loss_pct=0.0,
    burst_loss=False,
    seed=104,
)

FULL_LOSS_SAMPLES_PER_STAT = 4_800
MAX_CONSECUTIVE_FULL_LOSS_STATS = 20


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
        caller.expect_event(lambda event: is_call_state(event, "Connected"), timeout=20.0),
        callee.expect_event(lambda event: is_call_state(event, "Connected"), timeout=20.0),
    )


def _assert_no_sustained_full_loss(actor_name: str, stats: list[dict]) -> None:
    longest_run = _longest_full_loss_run(stats)
    max_loss = max_stat_value(stats, "loss")
    max_download = max_stat_value(stats, "download_bandwidth")

    assert not _has_sustained_full_loss_then_recovery(stats), (
        f"{actor_name} recorded issue #44 sustained full-loss then recovery; "
        f"longest_run={longest_run}, "
        f"max_loss={max_loss}, max_download_bandwidth={max_download}, stats={stats}"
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
    await connect_pair_sessions(alice, bob)

    call_ids: list[int] = []
    for text in ("Première appel", "Deuxième appel 📞"):
        started_at, _bob_index = await call_and_wait_connected_since(alice, bob, label=text)
        await send_ok(
            bob,
            "bob",
            {
                "cmd": "send_chat",
                "args": {"contact_id": "alice", "text": text, "attachments": []},
            },
        )
        received = await wait_for_message_since(
            alice,
            started_at,
            lambda message: message.get("type") == "message_received",
            timeout=20.0,
            description=f"alice receives {text}",
        )
        await send_ok(bob, "bob", {"cmd": "end_call", "args": {}})
        await wait_for_message_since(
            alice,
            started_at,
            lambda message: is_call_state(message, "CallEnded"),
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
@pytest.mark.parametrize(
    "profile", [REPEATED_CALL_PROFILE], ids=lambda profile: profile.name
)
async def test_call_repeated_without_restart_keeps_remote_audio(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    _ = topology, profile
    await run_scenario("call_repeated_without_restart.yaml", cli_pair)

    alice = cli_pair["alice"]
    bob = cli_pair["bob"]

    await _start_call_and_wait_connected(
        alice,
        bob,
        caller_contact_id="bob",
        callee_contact_id="alice",
    )

    first_call_bob_stats = await collect_statistics_window(bob, duration=3.0)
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

    second_call_bob_stats = await collect_statistics_window(bob, duration=4.0)
    _assert_no_sustained_full_loss("bob during second call", second_call_bob_stats)
    max_second_call_output = max_stat_value(second_call_bob_stats, "output_level")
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
        add_contact(alice, "bob", bob_peer_id),
        add_contact(bob, "alice", alice_peer_id),
    )

    start_responses = await asyncio.gather(
        alice.send({"cmd": "start_session", "args": {"contact_id": "bob"}}),
        bob.send({"cmd": "start_session", "args": {"contact_id": "alice"}}),
    )
    assert all(response.get("ok") is True for response in start_responses)
    await asyncio.gather(
        alice.expect_event(
            lambda event: event.get("type") == "session_status"
            and name_of_status(event.get("status")) == "Connected",
            timeout=20.0,
        ),
        bob.expect_event(
            lambda event: event.get("type") == "session_status"
            and name_of_status(event.get("status")) == "Connected",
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
