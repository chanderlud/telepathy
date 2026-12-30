"""How the packet capture reads a packet and finds a Peer ID in it."""

from __future__ import annotations

import struct

import pytest

from harness.capture import Packet, parse_packet

PEER_ID = "cfb39b74c46d1a665b70b0c1bc0e8502997e1654ff04ba9310171bdfbf6c19db"
Z_BASE_32 = "3633s7grpwpgcs5osdy5adwfykczhf1w9hnmiraonhp79x5cd8po"
BASE_32 = "z6zzw5genungmw3qwda3ydufakmx4fsu74clveyqc4n57p3mdhnq"
DNS_QUERY = struct.pack("!4H", 40142, 53, 20, 0) + b"_iroh\x03dns"


def _ethernet(ethertype: int, body: bytes) -> bytes:
    addresses = bytes.fromhex("9a1c4be0720d" + "5e03d8f1a6c4")
    return addresses + struct.pack("!H", ethertype) + body


def _ipv4(protocol: int, body: bytes, options: bytes = b"") -> bytes:
    header = bytes([0x45 + len(options) // 4]) + bytes(8) + bytes([protocol]) + bytes(2)
    return _ethernet(0x0800, header + bytes([100, 80, 0, 2, 192, 168, 254, 2]) + options + body)


def _ipv6(protocol: int, body: bytes) -> bytes:
    addresses = bytes.fromhex("fd00" + "00" * 13 + "02" + "fd00" + "00" * 13 + "35")
    return _ethernet(0x86DD, bytes(6) + bytes([protocol, 64]) + addresses + body)


@pytest.mark.parametrize(
    ("frame", "expected"),
    [
        (_ipv4(17, DNS_QUERY), ("udp", "100.80.0.2", 40142, "192.168.254.2", 53)),
        (_ipv4(6, struct.pack("!2H", 51000, 8080)), ("tcp", "100.80.0.2", 51000, "192.168.254.2", 8080)),
        # The ports come after the options of the header.
        (
            _ipv4(17, DNS_QUERY, options=bytes(8)),
            ("udp", "100.80.0.2", 40142, "192.168.254.2", 53),
        ),
        (_ipv6(17, DNS_QUERY), ("udp", "fd00::2", 40142, "fd00::35", 53)),
        (_ipv4(1, b"\x08\x00\x00\x00"), ("1", "100.80.0.2", 0, "192.168.254.2", 0)),
        (_ethernet(0x0806, bytes(28)), ("", "", 0, "", 0)),
    ],
    ids=["udp", "tcp", "options", "ipv6", "icmp", "arp"],
)
def test_packet_is_read_with_its_protocol_and_both_ends(
    frame: bytes, expected: tuple[str, str, int, str, int]
) -> None:
    assert parse_packet(frame) == Packet(frame, *expected)


@pytest.mark.parametrize(
    "spelling",
    [
        bytes.fromhex(PEER_ID),
        PEER_ID.encode(),
        PEER_ID.upper().encode(),
        # A DNS label, whose case a resolver can vary.
        b"\x05_iroh\x34" + Z_BASE_32.upper().encode() + b"\x03dns",
        BASE_32.encode(),
    ],
    ids=["bytes", "hex", "upper case hex", "DNS label", "base32"],
)
def test_peer_id_is_found_in_every_spelling(spelling: bytes) -> None:
    assert Packet(b"before" + spelling + b"after").mentions(PEER_ID)


def test_packet_without_the_peer_id_does_not_mention_it() -> None:
    assert not Packet(b"\x05_iroh\x34" + Z_BASE_32[:-1].encode()).mentions(PEER_ID)


def test_packet_is_with_the_port_it_comes_from_or_goes_to() -> None:
    packet = Packet(b"", "tcp", "100.80.0.2", 51000, "192.168.254.2", 8080)
    assert packet.is_with("192.168.254.2", 8080)
    assert packet.is_with("100.80.0.2", 51000)
    assert not packet.is_with("192.168.254.2", 51000)
    assert not packet.is_with("100.80.0.2", 8080)
