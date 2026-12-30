"""Contacts are looked up on the PKARR server alone, and no Peer ID goes to anyone else."""

from __future__ import annotations

import sys
from pathlib import Path
from urllib.parse import urlsplit

import pytest

from harness.capture import Packet, PacketCapture
from harness.process import CliProcess, terminate_all
from harness.topology import NetworkProfile, TopologyManager

from .test_scenarios import (
    NETWORK_PROFILES,
    _add_contact,
    _command_output,
    _generate_identity,
    _is_session_status,
    _peer_id_to_z32,
    _send_ok,
    _set_identity_on_actor,
    _wait_for_message_since,
    topology,
    wait_for_pkarr_published,
    wait_for_relay_ready,
)

__all__ = ["test_a_contact_is_looked_up_on_the_pkarr_server_alone", "topology"]

# Nothing listens on the discard port of the host that runs the services.
CLOSED_PORT = 9
# An address for documentation (RFC 5737), so the query of the test reaches nobody.
NO_DNS_SERVER = "192.0.2.53"
DNS_PORT = 53

SEND_DNS_QUERY = r"""
import socket, struct, sys
labels = b"".join(bytes([len(part)]) + part.encode() for part in sys.argv[2].split("."))
query = struct.pack("!6H", 7, 256, 1, 0, 0, 0) + labels + b"\0" + struct.pack("!2H", 16, 1)
socket.socket(socket.AF_INET, socket.SOCK_DGRAM).sendto(query, (sys.argv[1], 53))
"""


async def _started(cli: CliProcess) -> str:
    await cli.start()
    peer_id = await _set_identity_on_actor(cli, _generate_identity())
    await _send_ok(cli, "cli", {"cmd": "start_manager", "args": {}})
    await wait_for_relay_ready(cli)
    return peer_id


def _endpoints(packets: list[Packet]) -> set[tuple[str, str, int]]:
    return {(packet.protocol, packet.destination, packet.destination_port) for packet in packets}


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
@pytest.mark.parametrize("lookup", ["found", "never published", "server unavailable"])
async def test_a_contact_is_looked_up_on_the_pkarr_server_alone(
    topology: TopologyManager,
    binaries: dict[str, str],
    tmp_path: Path,
    profile: NetworkProfile,
    lookup: str,
) -> None:
    _ = profile
    relay = urlsplit(topology.relay_url)
    pkarr = urlsplit(topology.pkarr_relay)
    if lookup == "server unavailable":
        pkarr = pkarr._replace(netloc=f"{pkarr.hostname}:{CLOSED_PORT}")
    amara_namespace, birgit_namespace = topology.client_namespaces

    def cli(namespace: str, pkarr_relay: str) -> CliProcess:
        return CliProcess(
            binary_path=binaries["cli"],
            namespace=namespace,
            listen_port=0,
            bind_addresses=["0.0.0.0"],
            relay_url=topology.relay_url,
            pkarr_relay=pkarr_relay,
        )

    amara = cli(amara_namespace, pkarr.geturl())
    birgit = cli(birgit_namespace, topology.pkarr_relay)
    try:
        contact = _generate_identity().peer_id_hex
        if lookup != "never published":
            contact = await _started(birgit)
            await wait_for_pkarr_published([(birgit, birgit_namespace)], topology)
        async with PacketCapture(amara_namespace, tmp_path / "packets") as capture:
            amara_peer_id = await _started(amara)
            await _add_contact(amara, "birgit", contact)
            if lookup == "found":
                await _add_contact(birgit, "amara", amara_peer_id)
            index = len(amara.stdout_lines())
            await _send_ok(amara, "amara", {"cmd": "start_session", "args": {"contact_id": "birgit"}})
            outcome = "Connected" if lookup == "found" else "Inactive"
            await _wait_for_message_since(
                amara,
                index,
                lambda message: _is_session_status(message, contact, outcome),
                timeout=60.0,
                description=f"the session with a contact that is {lookup}",
            )
            # Proves that the capture sees a lookup over DNS.
            await _command_output(
                "ip", "netns", "exec", amara_namespace, sys.executable, "-c", SEND_DNS_QUERY,
                NO_DNS_SERVER, f"_iroh.{_peer_id_to_z32(contact)}.dns.iroh.example",
            )  # fmt: skip
            packets = await capture.finish()
    finally:
        await terminate_all([amara, birgit])

    planted = {("udp", NO_DNS_SERVER, DNS_PORT)}
    assert pkarr.hostname is not None and pkarr.port is not None
    assert relay.hostname is not None and relay.port is not None
    to_pkarr = [packet for packet in packets if packet.is_with(pkarr.hostname, pkarr.port)]
    assert to_pkarr, "the PKARR server was not asked"
    if lookup != "server unavailable":
        request = f"GET {pkarr.path}/{_peer_id_to_z32(contact)} ".encode()
        assert any(request in packet.frame for packet in to_pkarr)

    elsewhere = [
        packet
        for packet in packets
        if (packet.mentions(contact) or packet.mentions(amara_peer_id))
        and not packet.is_with(pkarr.hostname, pkarr.port)
        and not packet.is_with(relay.hostname, relay.port)
    ]
    assert _endpoints(elsewhere) == planted
    # Every server here has an IP address, so there is no name to look up either.
    asked = [packet for packet in packets if packet.destination_port == DNS_PORT]
    assert _endpoints(asked) == planted
