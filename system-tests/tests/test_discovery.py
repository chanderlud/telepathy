from __future__ import annotations

import socket
import threading

import pytest

from harness.discovery import (
    HttpReadinessProbe,
    ReadinessTimeoutError,
    wait_for_readiness,
)


class NeverReadyProbe:
    def ready(self, timeout: float) -> bool:
        _ = timeout
        return False


def test_bounded_http_readiness_uses_live_socket() -> None:
    tcp = socket.socket()
    tcp.bind(("127.0.0.1", 0))
    tcp.listen()
    tcp_port = tcp.getsockname()[1]

    def serve_http() -> None:
        connection, _ = tcp.accept()
        connection.recv(4096)
        connection.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
        connection.close()

    http_thread = threading.Thread(target=serve_http)
    http_thread.start()
    try:
        wait_for_readiness((HttpReadinessProbe("127.0.0.1", tcp_port, "/"),), timeout=2.0)
    finally:
        http_thread.join(timeout=2.0)
        tcp.close()


def test_readiness_reports_timeout() -> None:
    with pytest.raises(ReadinessTimeoutError, match="0.010"):
        wait_for_readiness((NeverReadyProbe(),), timeout=0.01)
