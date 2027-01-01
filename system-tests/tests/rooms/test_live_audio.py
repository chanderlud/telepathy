"""Live audio settings in a room with multiple listeners and talkers."""

from __future__ import annotations

import asyncio

import pytest

from harness.clients.audio import (
    BUILT_IN,
    BUILT_IN_SIGNAL,
    USB,
    USB_SIGNAL,
    drain_playback,
    exercise_live_devices_and_denoise,
    measure_download_rate,
    set_codec,
    set_device,
    wait_for_playback,
)
from harness.clients.messages import call_state_name, send_ok
from harness.clients.rooms import RoomCliGroup, join_room_from_all, wait_for_room_mesh_connected
from harness.clients.sessions import add_all_contacts
from harness.network_profiles import NETWORK_PROFILES
from harness.topology import NetworkProfile


@pytest.mark.asyncio
@pytest.mark.capture_audio_frame_indices
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_room_changes_live_devices_and_denoise_and_keeps_its_codec(
    room_cli_three: RoomCliGroup, profile: NetworkProfile
) -> None:
    actors = room_cli_three.actors
    alice, bob, carol = (actors[name] for name in ("alice", "bob", "carol"))
    await send_ok(carol, "carol", {"cmd": "set_muted", "args": {"value": True}})
    await add_all_contacts(actors)
    await join_room_from_all(actors)
    await wait_for_room_mesh_connected(actors, stability_window=0)
    origins = {name: len(actor.stdout_lines()) for name, actor in actors.items()}

    await exercise_live_devices_and_denoise(alice, bob)
    await set_device(carol, "input", USB)
    await drain_playback(bob)
    before = await measure_download_rate(bob)
    while_muted = await drain_playback(bob)
    assert any(index in BUILT_IN_SIGNAL for index, _ in while_muted)
    assert not any(index in USB_SIGNAL for index, _ in while_muted)
    await asyncio.gather(set_codec(alice, enabled=False), set_codec(bob, enabled=False))
    after = await measure_download_rate(bob)
    await drain_playback(bob)
    await wait_for_playback(bob, BUILT_IN, BUILT_IN_SIGNAL)
    assert 0.8 * before < after < 1.2 * before, (before, after)
    await asyncio.gather(
        *(set_codec(actor, enabled=True, vbr=True, residual_bits=5.0) for actor in (alice, bob))
    )

    await send_ok(carol, "carol", {"cmd": "set_muted", "args": {"value": False}})
    await wait_for_playback(bob, BUILT_IN, BUILT_IN_SIGNAL, USB_SIGNAL)
    await set_device(bob, "output", USB)
    await wait_for_playback(bob, USB, BUILT_IN_SIGNAL, USB_SIGNAL)
    await set_device(bob, "output", None)
    await wait_for_playback(bob, BUILT_IN, BUILT_IN_SIGNAL, USB_SIGNAL)

    for name, actor in actors.items():
        changes = [
            line for line in actor.stdout_lines()[origins[name]:] if line.get("type") == "call_state"
        ]
        assert not any(
            call_state_name(line["state"]) in {"RoomLeave", "RoomJoin", "CallEnded"}
            for line in changes
        ), (name, changes)
