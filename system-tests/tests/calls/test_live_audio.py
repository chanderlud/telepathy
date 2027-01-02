"""Audio changes on an established direct call."""

from __future__ import annotations

import asyncio

import pytest

from harness.clients.audio import (
    BUILT_IN,
    BUILT_IN_SIGNAL,
    PROBE,
    SUPPRESSED_SIGNAL,
    USB,
    USB_SIGNAL,
    ProbeError,
    exercise_live_devices_and_denoise,
    set_codec,
    set_device,
    wait_for_playback,
    wait_for_probe,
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
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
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
@pytest.mark.parametrize("profile", NETWORK_PROFILES[:2], ids=lambda profile: profile.name)
async def test_direct_call_renegotiates_codec_in_both_directions(
    cli_pair: dict[str, CliProcess], profile: NetworkProfile
) -> None:
    alice, bob = cli_pair["alice"], cli_pair["bob"]
    await asyncio.gather(set_codec(alice, enabled=False), set_codec(bob, enabled=False))
    await connect_pair_sessions(alice, bob)
    origins = await call_and_wait_connected_since(alice, bob, label="live codec changes")

    async def expect_both(expected: ProbeError) -> None:
        await asyncio.gather(wait_for_probe(alice, expected), wait_for_probe(bob, expected))

    await asyncio.gather(set_device(alice, "input", PROBE), set_device(bob, "input", PROBE))
    await expect_both(ProbeError.PCM)
    await set_codec(alice, enabled=True)
    await expect_both(ProbeError.CBR_8)
    await set_codec(bob, enabled=True, vbr=True, residual_bits=2.0)
    await expect_both(ProbeError.VBR_2)
    await set_codec(bob, enabled=False)
    await expect_both(ProbeError.CBR_8)
    await set_codec(alice, enabled=False)
    await expect_both(ProbeError.PCM)

    await _finish_original_call(alice, bob, origins)


@pytest.mark.asyncio
@pytest.mark.capture_audio_frame_indices
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_direct_call_can_enable_noise_suppression_after_starting_at_24khz(
    cli_pair: dict[str, CliProcess], profile: NetworkProfile
) -> None:
    alice, bob = cli_pair["alice"], cli_pair["bob"]
    await set_device(alice, "input", USB)
    await set_device(bob, "output", USB)
    await connect_pair_sessions(alice, bob)
    origins = await call_and_wait_connected_since(alice, bob, label="24 kHz headset")
    await wait_for_playback(bob, USB, USB_SIGNAL)
    for enabled, expected in [(True, SUPPRESSED_SIGNAL), (False, USB_SIGNAL)]:
        await send_ok(alice, "alice", {"cmd": "set_denoise", "args": {"value": enabled}})
        await wait_for_playback(bob, USB, expected)
    await set_device(alice, "input", None)
    await wait_for_playback(bob, USB, BUILT_IN_SIGNAL)
    await _finish_original_call(alice, bob, origins)
