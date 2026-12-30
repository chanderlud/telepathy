"""The networks that the system tests run on."""

from __future__ import annotations

from harness.topology import NetworkProfile

NETWORK_PROFILES = [
    NetworkProfile(
        name="clean",
        delay_ms=0,
        jitter_ms=0,
        loss_pct=0.0,
        burst_loss=False,
        seed=100,
    ),
    NetworkProfile(
        name="wan",
        delay_ms=80,
        jitter_ms=20,
        loss_pct=0.2,
        burst_loss=False,
        seed=101,
    ),
    NetworkProfile(
        name="bad_mobile",
        delay_ms=250,
        jitter_ms=100,
        loss_pct=3.0,
        burst_loss=True,
        seed=102,
    ),
    NetworkProfile(
        name="satellite",
        delay_ms=350,
        jitter_ms=150,
        loss_pct=8.0,
        burst_loss=True,
        seed=103,
    ),
]
