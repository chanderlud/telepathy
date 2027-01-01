"""Observe what the CLI's capture host actually plays."""

from __future__ import annotations

import asyncio
from collections import deque
from statistics import median

from harness.clients.messages import assert_ack_error_contains, send_ok, wait_for_message_since
from harness.process import CliProcess

BUILT_IN = "mock"
USB = "usb"
BUILT_IN_SIGNAL = range(60, 4097)
USB_SIGNAL = range(-4096, -59)
SUPPRESSED_SIGNAL = range(-19, 20)


async def set_codec(
    actor: CliProcess, *, enabled: bool, vbr: bool = False, residual_bits: float = 8.0
) -> None:
    await send_ok(
        actor,
        actor.namespace,
        {
            "cmd": "set_codec_config",
            "args": {"enabled": enabled, "vbr": vbr, "residual_bits": residual_bits},
        },
    )


async def set_device(actor: CliProcess, direction: str, device_id: str | None) -> None:
    await send_ok(
        actor,
        actor.namespace,
        {"cmd": f"set_{direction}_device", "args": {"id": device_id}},
    )


async def drain_playback(actor: CliProcess) -> list[tuple[int, str]]:
    reply = await asyncio.wait_for(actor.send({"cmd": "drain_audio_frame_indices"}), timeout=5.0)
    assert reply.get("kind") == "result", reply
    return list(zip(reply["data"]["indices"], reply["data"]["output_device_ids"], strict=True))


async def wait_for_playback(actor: CliProcess, output: str, *signals: range) -> None:
    recent: deque[tuple[int, str]] = deque(maxlen=24)
    loop = asyncio.get_running_loop()
    deadline = loop.time() + 5.0
    while True:
        recent.extend(await drain_playback(actor))
        if all(device == output for _, device in recent) and all(
            sum(index in signal for index, _ in recent) >= 6 for signal in signals
        ):
            return
        remaining = deadline - loop.time()
        assert remaining > 0, (
            f"{actor.namespace} did not play {signals} on {output}, last frames {list(recent)}"
        )
        await wait_for_message_since(
            actor,
            len(actor.stdout_lines()),
            lambda message: message.get("type") == "statistics",
            timeout=remaining,
            description=f"{actor.namespace} statistics while waiting for playback on {output}",
        )


async def exercise_live_devices_and_denoise(source: CliProcess, listener: CliProcess) -> None:
    await wait_for_playback(listener, BUILT_IN, BUILT_IN_SIGNAL)
    await set_device(source, "input", USB)
    await wait_for_playback(listener, BUILT_IN, USB_SIGNAL)
    await set_device(listener, "output", USB)
    await wait_for_playback(listener, USB, USB_SIGNAL)

    for actor, direction in [(source, "input"), (listener, "output")]:
        reply = await asyncio.wait_for(
            actor.send({"cmd": f"set_{direction}_device", "args": {"id": "Écouteurs débranchés"}}),
            timeout=15.0,
        )
        assert_ack_error_contains(reply, "Écouteurs débranchés")
        await drain_playback(listener)
        await wait_for_playback(listener, USB, USB_SIGNAL)

    await set_device(source, "input", None)
    await wait_for_playback(listener, USB, BUILT_IN_SIGNAL)
    await set_device(listener, "output", None)
    await wait_for_playback(listener, BUILT_IN, BUILT_IN_SIGNAL)

    for enabled, signal in [(True, SUPPRESSED_SIGNAL), (False, BUILT_IN_SIGNAL)]:
        await send_ok(
            source, source.namespace, {"cmd": "set_denoise", "args": {"value": enabled}}
        )
        await wait_for_playback(listener, BUILT_IN, signal)


async def measure_download_rate(actor: CliProcess) -> float:
    counters: list[int] = []
    while len(counters) < 4:
        previous = counters[-1] if counters else 0
        sample = await wait_for_message_since(
            actor,
            len(actor.stdout_lines()),
            lambda message: message.get("type") == "statistics"
            and message["download_bandwidth"] > previous,
            timeout=6.0,
            description=f"{actor.namespace} downloads audio after {previous} bytes",
        )
        counters.append(sample["download_bandwidth"])
    # Each distinct counter is sampled by the connection monitor once per second.
    return median(right - left for left, right in zip(counters, counters[1:]))
