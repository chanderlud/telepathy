"""Audio changes on an established direct call."""

from __future__ import annotations

import asyncio

import pytest

from harness.clients.audio import (
    BUILT_IN,
    BUILT_IN_SIGNAL,
    drain_playback,
    exercise_live_devices_and_denoise,
    measure_download_rate,
    set_codec,
    wait_for_playback,
)
from harness.clients.calls import call_and_wait_connected_since
from harness.clients.messages import is_call_state, send_ok, wait_for_message_since
from harness.clients.sessions import connect_pair_sessions
from harness.network_profiles import NETWORK_PROFILES
from harness.process import CliProcess
from harness.topology import NetworkProfile


async def _finish_original_call(alice: CliProcess, bob: CliProcess, origins: tuple[int, int]) -> None:
    for actor, start in zip((alice, bob), origins, strict=True):
        states = [line for line in actor.stdout_lines()[start:] if line.get("type") == "call_state"]
        assert len({line["call_id"] for line in states}) == 1, states
        assert sum(is_call_state(line, "Connected") for line in states) == 1, states
        assert not any(is_call_state(line, "CallEnded") for line in states), states

    before_end = len(bob.stdout_lines())
    await send_ok(alice, "alice", {"cmd": "end_call"})
    await wait_for_message_since(
        bob,
        before_end,
        lambda line: is_call_state(line, "CallEnded"),
        timeout=10.0,
        description="bob sees alice end the call",
    )


@pytest.mark.asyncio
@pytest.mark.capture_audio_frame_indices
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_direct_call_changes_devices_and_noise_suppression(
    cli_pair: dict[str, CliProcess], profile: NetworkProfile
) -> None:
    alice, bob = cli_pair["alice"], cli_pair["bob"]
    await connect_pair_sessions(alice, bob)
    origins = await call_and_wait_connected_since(alice, bob, label="live microphone and speaker")

    await exercise_live_devices_and_denoise(alice, bob)
    await wait_for_playback(alice, BUILT_IN, BUILT_IN_SIGNAL)
    await _finish_original_call(alice, bob, origins)


@pytest.mark.asyncio
@pytest.mark.capture_audio_frame_indices
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_direct_call_renegotiates_codec_in_both_directions(
    cli_pair: dict[str, CliProcess], profile: NetworkProfile
) -> None:
    alice, bob = cli_pair["alice"], cli_pair["bob"]
    await asyncio.gather(set_codec(alice, enabled=False), set_codec(bob, enabled=False))
    await connect_pair_sessions(alice, bob)
    origins = await call_and_wait_connected_since(alice, bob, label="live codec changes")

    async def measure() -> list[float]:
        traffic = await asyncio.gather(measure_download_rate(alice), measure_download_rate(bob))
        await asyncio.gather(drain_playback(alice), drain_playback(bob))
        await asyncio.gather(
            wait_for_playback(alice, BUILT_IN, BUILT_IN_SIGNAL),
            wait_for_playback(bob, BUILT_IN, BUILT_IN_SIGNAL),
        )
        return traffic

    raw = await measure()
    await set_codec(alice, enabled=True)
    cbr = await measure()
    await set_codec(bob, enabled=True, vbr=True, residual_bits=2.0)
    vbr = await measure()
    await set_codec(bob, enabled=False)
    cbr_again = await measure()
    await set_codec(alice, enabled=False)
    raw_again = await measure()

    for actor, high, medium, low, medium_again, high_again in zip(
        ("alice", "bob"), raw, cbr, vbr, cbr_again, raw_again, strict=True
    ):
        samples = (high, medium, low, medium_again, high_again)
        assert medium < high * 0.8, (actor, samples)
        assert low < medium * 0.75, (actor, samples)
        assert 0.8 * medium < medium_again < 1.2 * medium, (actor, samples)
        assert 0.8 * high < high_again < 1.2 * high, (actor, samples)

    await _finish_original_call(alice, bob, origins)
