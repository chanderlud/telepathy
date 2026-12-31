"""Runs the topology in the network the launcher made."""

from __future__ import annotations

import re

import pytest

from harness.network_profiles import NETWORK_PROFILES
from harness.topology import NetworkProfile, TopologyManager, command_output


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", NETWORK_PROFILES, ids=lambda profile: profile.name)
async def test_network_profile_shapes_what_each_client_sends(
    topology: TopologyManager,
    profile: NetworkProfile,
) -> None:
    """The scenarios pass on any network, so they cannot show a profile that was not applied."""
    alice, bob = topology.client_namespaces
    for namespace in (alice, bob):
        interface = topology._client_ifaces[namespace]
        shown = await command_output(
            "ip", "netns", "exec", namespace, "tc", "qdisc", "show", "dev", interface
        )
        # Newer versions of tc also print the seed of the random loss.
        qdisc = re.sub(r" seed \d+$", "", " ".join(shown.split()))
        if profile.delay_ms == 0 and profile.loss_pct == 0:
            assert "netem" not in qdisc, f"{namespace} shapes a clean profile: {qdisc}"
            continue
        correlation = " 25%" if profile.burst_loss else ""
        shaping = (
            f"delay {profile.delay_ms}ms {profile.jitter_ms}ms "
            f"loss {profile.loss_pct:g}%{correlation}"
        )
        assert qdisc.startswith("qdisc netem") and qdisc.endswith(shaping), (
            f"{namespace}: expected {shaping!r} in {qdisc!r}"
        )

    if profile.delay_ms == 0:
        return
    _, bob_address = TopologyManager._client_addresses(topology._worker_index, 2, 1)
    ping = await command_output(
        "ip", "netns", "exec", alice, "ping", "-c", "8", "-i", "0.2", "-q", bob_address
    )
    fastest = re.search(r"= ([0-9.]+)/", ping)
    assert fastest is not None, f"no reply from {bob_address}: {ping}"
    # The request and the reply each wait at least the delay less the jitter.
    assert float(fastest.group(1)) >= 2 * (profile.delay_ms - profile.jitter_ms), ping


@pytest.mark.asyncio
async def test_topology_teardown_removes_what_setup_created(worker_tag: str) -> None:
    manager = TopologyManager(worker_id=f"{worker_tag}-teardown")
    gateways = [
        TopologyManager._interface_names(manager._worker_index, index)[0] for index in range(2)
    ]

    async def present() -> list[str]:
        namespaces = (await command_output("ip", "netns", "list")).split()
        forwarding = await command_output("iptables", "-S", "FORWARD")
        links = await command_output("ip", "-o", "link", "show")
        found = [name for name in manager_namespaces if name in namespaces]
        for gateway in gateways:
            found += [
                rule
                for rule in (f"-i {gateway} -j ACCEPT", f"-o {gateway} -j ACCEPT")
                if f"-A FORWARD {rule}" in forwarding
            ]
            found += [gateway] if f": {gateway}@" in links else []
        return found

    try:
        await manager.setup(num_clients=2, profile=NETWORK_PROFILES[0])
        manager_namespaces = list(manager.client_namespaces)
        created = await present()
    finally:
        await manager.teardown()

    assert len(created) == 8, f"setup left out a namespace, a link or a rule: {created}"
    assert await present() == []
