"""Live audio settings while the CLI plays the microphone back locally."""

from __future__ import annotations

import pytest

from harness.clients.audio import (
    BUILT_IN,
    BUILT_IN_SIGNAL,
    drain_playback,
    exercise_live_devices_and_denoise,
    set_codec,
    wait_for_playback,
)
from harness.clients.messages import send_ok, wait_for_message_since
from harness.network_profiles import NETWORK_PROFILES
from harness.process import CliProcess
from harness.topology import NetworkProfile


@pytest.mark.asyncio
@pytest.mark.capture_audio_frame_indices
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_audio_loopback_changes_settings_while_playing(
    cli_pair: dict[str, CliProcess], profile: NetworkProfile
) -> None:
    alice = cli_pair["alice"]
    start = len(alice.stdout_lines())
    await send_ok(alice, "alice", {"id": "loopback", "cmd": "audio_test"})
    await exercise_live_devices_and_denoise(alice, alice)

    await set_codec(alice, enabled=False)
    await drain_playback(alice)
    await wait_for_playback(alice, BUILT_IN, BUILT_IN_SIGNAL)
    await set_codec(alice, enabled=True, vbr=False, residual_bits=2.0)
    await drain_playback(alice)
    await wait_for_playback(alice, BUILT_IN, BUILT_IN_SIGNAL)
    assert not any(line.get("type") == "audio_test_result" for line in alice.stdout_lines()[start:])

    await send_ok(alice, "alice", {"cmd": "end_call"})
    result = await wait_for_message_since(
        alice,
        start,
        lambda line: line.get("type") == "audio_test_result" and line.get("request_id") == "loopback",
        timeout=10.0,
        description="the original loopback completes",
    )
    assert result.get("ok") is True, result
