"""Records every packet that enters or leaves the network namespace of a client."""

from __future__ import annotations

import asyncio
import base64
import ipaddress
import select
import signal
import socket
import struct
import sys
from contextlib import suppress
from dataclasses import dataclass
from pathlib import Path
from typing import Final

import zbase32

from harness.process import _build_exec_args

_SYSTEM_TEST_ROOT: Final = Path(__file__).resolve().parents[1]
_ETH_P_ALL: Final = 3
_ETHERNET_HEADER: Final = 14
_ETHERTYPE_IPV4: Final = 0x0800
_ETHERTYPE_IPV6: Final = 0x86DD
_IPV6_HEADER: Final = 40
_PROTOCOLS: Final = {socket.IPPROTO_TCP: "tcp", socket.IPPROTO_UDP: "udp"}
_SOL_PACKET: Final = 263
_PACKET_STATISTICS: Final = 6
_RECEIVE_BUFFER_BYTES: Final = 8 * 1024 * 1024
_FRAME_LENGTH: Final = struct.Struct("!I")
_COMMAND_TIMEOUT_SECONDS: Final = 10.0


@dataclass(frozen=True)
class Packet:
    """`frame` is the whole packet. The addresses are empty for other traffic than IP, and
    the ports are zero for other protocols than TCP and UDP."""

    frame: bytes
    protocol: str = ""
    source: str = ""
    source_port: int = 0
    destination: str = ""
    destination_port: int = 0

    def mentions(self, peer_id_hex: str) -> bool:
        """Whether the packet has the Peer ID in it, as bytes or in a spelling that iroh
        uses. DNS names have no case, so the case of a spelling does not matter."""
        key = bytes.fromhex(peer_id_hex)
        spellings = (peer_id_hex, zbase32.encode(key), base64.b32encode(key).decode().rstrip("="))
        text = self.frame.lower()
        return key in self.frame or any(name.lower().encode() in text for name in spellings)

    def is_with(self, address: str, port: int) -> bool:
        """Whether the packet goes to this port or comes from it."""
        return (address, port) in (
            (self.source, self.source_port),
            (self.destination, self.destination_port),
        )


def parse_packet(frame: bytes) -> Packet:
    ethertype = int.from_bytes(frame[12:14], "big")
    ip = frame[_ETHERNET_HEADER:]
    if ethertype == _ETHERTYPE_IPV4:
        number, addresses, transport = ip[9], (ip[12:16], ip[16:20]), ip[(ip[0] & 0x0F) * 4 :]
    elif ethertype == _ETHERTYPE_IPV6:
        number, addresses, transport = ip[6], (ip[8:24], ip[24:40]), ip[_IPV6_HEADER:]
    else:
        return Packet(frame)
    source, destination = (str(ipaddress.ip_address(address)) for address in addresses)
    protocol = _PROTOCOLS.get(number)
    if protocol is None:
        return Packet(frame, str(number), source, 0, destination, 0)
    source_port, destination_port = struct.unpack("!HH", transport[:4])
    return Packet(frame, protocol, source, source_port, destination, destination_port)


class PacketCapture:
    def __init__(self, namespace: str, path: Path) -> None:
        self._namespace = namespace
        self._path = path
        self._process: asyncio.subprocess.Process | None = None

    async def __aenter__(self) -> PacketCapture:
        command = _build_exec_args(
            self._namespace, sys.executable, ["-m", "harness.capture", str(self._path)]
        )
        self._process = await asyncio.create_subprocess_exec(
            *command, stdout=asyncio.subprocess.PIPE, cwd=_SYSTEM_TEST_ROOT
        )
        try:
            assert await self._line() == "ready"
        except BaseException:
            await self.__aexit__()
            raise
        return self

    async def __aexit__(self, *_: object) -> None:
        assert self._process is not None
        with suppress(ProcessLookupError):
            self._process.kill()
        await self._process.wait()

    async def finish(self) -> list[Packet]:
        """Ends the capture and returns its packets. Fails if the kernel dropped one."""
        assert self._process is not None
        self._process.send_signal(signal.SIGTERM)
        assert await self._line() == "dropped 0", "the capture is incomplete"
        data = self._path.read_bytes()
        packets = []
        position = 0
        while position < len(data):
            (length,) = _FRAME_LENGTH.unpack_from(data, position)
            position += _FRAME_LENGTH.size
            packets.append(parse_packet(data[position : position + length]))
            position += length
        return packets

    async def _line(self) -> str:
        assert self._process is not None and self._process.stdout is not None
        line = await asyncio.wait_for(self._process.stdout.readline(), _COMMAND_TIMEOUT_SECONDS)
        return line.decode().strip()


def _record(path: Path) -> None:
    stop_read, stop_write = socket.socketpair()
    stop_write.setblocking(False)
    signal.set_wakeup_fd(stop_write.fileno())
    signal.signal(signal.SIGTERM, lambda *_: None)
    with (
        socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(_ETH_P_ALL)) as packets,
        path.open("wb") as output,
    ):
        packets.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, _RECEIVE_BUFFER_BYTES)
        packets.setblocking(False)
        print("ready", flush=True)
        stopped = False
        while not stopped:
            readable, _, _ = select.select([packets, stop_read], [], [])
            stopped = stop_read in readable
            # What has arrived before the stop still belongs to the capture.
            with suppress(BlockingIOError):
                while True:
                    frame = packets.recv(65536)
                    output.write(_FRAME_LENGTH.pack(len(frame)) + frame)
        statistics = packets.getsockopt(_SOL_PACKET, _PACKET_STATISTICS, 8)
    _, dropped = struct.unpack("II", statistics)
    print(f"dropped {dropped}", flush=True)


if __name__ == "__main__":
    _record(Path(sys.argv[1]))
