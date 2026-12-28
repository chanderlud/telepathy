from __future__ import annotations

import contextlib
import socket
import threading
import time
from collections.abc import Callable, Iterator

import pytest

from harness.discovery import (
    DnsUdpReadinessProbe,
    HttpReadinessProbe,
    ReadinessTimeoutError,
    wait_for_readiness,
)


class NeverReadyProbe:
    def ready(self, timeout: float) -> bool:
        _ = timeout
        return False


def test_bounded_http_and_dns_udp_readiness_use_live_sockets() -> None:
    tcp = socket.socket()
    tcp.bind(("127.0.0.1", 0))
    tcp.listen()
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.bind(("127.0.0.1", 0))
    tcp_port = tcp.getsockname()[1]
    udp_port = udp.getsockname()[1]

    def serve_http() -> None:
        connection, _ = tcp.accept()
        connection.recv(4096)
        connection.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
        connection.close()

    def serve_dns() -> None:
        request, address = udp.recvfrom(512)
        udp.sendto(request[:2] + b"\x81\x80" + request[4:], address)

    http_thread = threading.Thread(target=serve_http)
    dns_thread = threading.Thread(target=serve_dns)
    http_thread.start()
    dns_thread.start()
    try:
        wait_for_readiness(
            (
                HttpReadinessProbe("127.0.0.1", tcp_port, "/"),
                DnsUdpReadinessProbe("127.0.0.1", udp_port),
            ),
            timeout=2.0,
        )
    finally:
        http_thread.join(timeout=2.0)
        dns_thread.join(timeout=2.0)
        tcp.close()
        udp.close()


def test_readiness_reports_timeout() -> None:
    with pytest.raises(ReadinessTimeoutError, match="0.010"):
        wait_for_readiness((NeverReadyProbe(),), timeout=0.01)


@contextlib.contextmanager
def _http_server(response: bytes | None) -> Iterator[int]:
    """Serves one reply per connection on a loopback port. None reads and never answers."""
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    listener.settimeout(0.05)
    stopped = threading.Event()
    open_connections: list[socket.socket] = []

    def serve() -> None:
        while not stopped.is_set():
            try:
                connection, _ = listener.accept()
            except TimeoutError:
                continue
            connection.settimeout(None)
            connection.recv(4096)
            if response is None:
                open_connections.append(connection)
                continue
            connection.sendall(response)
            connection.close()

    thread = threading.Thread(target=serve, daemon=True)
    thread.start()
    try:
        yield listener.getsockname()[1]
    finally:
        stopped.set()
        thread.join(timeout=2.0)
        listener.close()
        for connection in open_connections:
            connection.close()


@contextlib.contextmanager
def _dns_server(reply: Callable[[bytes], bytes | None]) -> Iterator[int]:
    server = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    server.bind(("127.0.0.1", 0))
    server.settimeout(0.05)
    stopped = threading.Event()

    def serve() -> None:
        while not stopped.is_set():
            try:
                request, address = server.recvfrom(512)
            except TimeoutError:
                continue
            response = reply(request)
            if response is not None:
                server.sendto(response, address)

    thread = threading.Thread(target=serve, daemon=True)
    thread.start()
    try:
        yield server.getsockname()[1]
    finally:
        stopped.set()
        thread.join(timeout=2.0)
        server.close()


def _unused_port(kind: socket.SocketKind) -> int:
    with socket.socket(socket.AF_INET, kind) as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


@pytest.mark.parametrize(
    ("status", "ready"),
    [(200, True), (404, True), (499, True), (500, False), (503, False), (199, False)],
)
def test_http_probe_takes_any_answer_but_a_server_error(status: int, ready: bool) -> None:
    response = f"HTTP/1.1 {status} Status\r\nContent-Length: 2\r\n\r\nok".encode()
    with _http_server(response) as port:
        assert HttpReadinessProbe("127.0.0.1", port, "/pkarr").ready(2.0) is ready


def test_http_probe_is_not_ready_without_a_server_or_an_answer() -> None:
    refused = HttpReadinessProbe("127.0.0.1", _unused_port(socket.SOCK_STREAM), "/")
    assert refused.ready(2.0) is False

    with _http_server(None) as port:
        started = time.monotonic()
        assert HttpReadinessProbe("127.0.0.1", port, "/").ready(0.2) is False
        assert time.monotonic() - started < 2.0, "the probe waited past its timeout"

    with _http_server(b"not HTTP at all\r\n\r\n") as port:
        assert HttpReadinessProbe("127.0.0.1", port, "/").ready(2.0) is False


@pytest.mark.parametrize(
    ("reply", "ready"),
    [
        (lambda request: request[:2] + b"\x81\x80" + request[4:], True),
        # A response of twelve bytes is a whole header.
        (lambda request: request[:2] + b"\x81\x83" + bytes(8), True),
        (lambda request: b"\x00\x00\x81\x80" + request[4:], False),
        # The query bit is still set: this is the request sent back.
        (lambda request: request, False),
        (lambda request: request[:2] + b"\x81\x80" + bytes(7), False),
        (lambda request: None, False),
    ],
    ids=["answer", "header only", "another id", "echoed query", "short", "silent"],
)
def test_dns_probe_wants_a_response_to_its_own_query(
    reply: Callable[[bytes], bytes | None], ready: bool
) -> None:
    with _dns_server(reply) as port:
        started = time.monotonic()
        assert DnsUdpReadinessProbe("127.0.0.1", port).ready(0.3) is ready
        assert time.monotonic() - started < 2.0, "the probe waited past its timeout"


class CountingProbe:
    """Ready from its nth call on."""

    def __init__(self, ready_from_call: int) -> None:
        self.ready_from_call = ready_from_call
        self.timeouts: list[float] = []

    def ready(self, timeout: float) -> bool:
        self.timeouts.append(timeout)
        return len(self.timeouts) >= self.ready_from_call


def test_readiness_asks_each_probe_until_it_is_ready_and_no_longer() -> None:
    first, late = CountingProbe(1), CountingProbe(4)

    wait_for_readiness((first, late), timeout=5.0)

    assert len(first.timeouts) == 1, "a ready probe was asked again"
    assert len(late.timeouts) == 4
    # A probe gets at most 200 ms, and never more than the time that is left.
    assert all(0 < timeout <= 0.2 for timeout in late.timeouts)


def test_readiness_times_out_while_one_probe_is_not_ready() -> None:
    ready, never = CountingProbe(1), NeverReadyProbe()
    started = time.monotonic()

    with pytest.raises(ReadinessTimeoutError, match="0.300"):
        wait_for_readiness((ready, never), timeout=0.3)

    assert 0.3 <= time.monotonic() - started < 2.0


def test_readiness_with_nothing_to_wait_for_returns() -> None:
    wait_for_readiness((), timeout=0.0)

