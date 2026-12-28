from __future__ import annotations

import asyncio
import ipaddress
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

from harness.topology import CLIENT_NETWORK, NetworkProfile, TopologyManager

SYSTEM_TEST_ROOT = Path(__file__).resolve().parents[1]

# DHCP host routes on GitHub-hosted runners: the AWS VPC resolver, then the Azure wire
# server and instance metadata service.
_RUNNER_UPLINK_ADDRESS = "10.0.137.67/20"
_RUNNER_GATEWAY = "10.0.128.1"
_RUNNER_DHCP_HOST_ROUTES = ("10.0.0.2", "168.63.129.16", "169.254.169.254")

_WORKER_ZERO_SETUP = """
import asyncio, json, sys
sys.path.insert(0, sys.argv[1])
from harness.topology import NetworkProfile, TopologyManager

async def main():
    topology = TopologyManager(worker_id="0")
    try:
        await topology.setup(num_clients=2, profile=NetworkProfile("clean", 0, 0, 0, False, 0))
    except RuntimeError as error:
        return {"setup": "failed", "error": str(error)}
    finally:
        await topology.teardown()
    return {"setup": "ok"}

print(json.dumps(asyncio.run(main())))
"""


class RecordingTopology(TopologyManager):
    def __init__(self) -> None:
        super().__init__()
        self.commands: list[tuple[str, ...]] = []

    async def _run(self, *args: str) -> str:
        self.commands.append(args)
        if args[:3] == ("ip", "route", "get"):
            return self._connected_route(args[3])
        return ""

    def _connected_route(self, address: str) -> str:
        # Mirrors `ip route get` when only the veth's connected /30 covers the client.
        for index, namespace in enumerate(self.client_namespaces):
            gateway_ip = self._gateway_ips.get(namespace)
            if gateway_ip is None:
                continue
            if ipaddress.ip_address(address) in ipaddress.ip_interface(f"{gateway_ip}/30").network:
                return f"{address} dev {self._root_ifaces[index]} src {gateway_ip} uid 0 \n    cache \n"
        raise AssertionError(f"no recorded veth subnet covers {address}")

    async def _delete_namespace_if_exists(self, namespace: str) -> None:
        _ = namespace

    async def _delete_link_if_exists(self, iface: str) -> None:
        _ = iface

    async def _allow_forwarding(self, iface: str) -> None:
        _ = iface

    async def _apply_profile(self, client_namespace: str, profile) -> None:
        _ = profile
        self.commands.append(("apply-profile", client_namespace))


class FailingForwardingTopology(RecordingTopology):
    def __init__(self, ping_errors: list[RuntimeError] | None = None) -> None:
        super().__init__()
        self.teardown_calls = 0
        forwarding_error = RuntimeError(
            "command failed: forwarding ping\n"
            "stdout: ping probe output\n"
            "stderr: ping probe failure"
        )
        self.ping_errors = ping_errors or [forwarding_error] * 3

    async def _run(self, *args: str) -> str:
        output = await super()._run(*args)
        if "ping" in args and self.ping_errors:
            raise self.ping_errors.pop(0)
        return output

    async def teardown(self) -> None:
        self.teardown_calls += 1
        await super().teardown()


class FailingSetupCommandTopology(RecordingTopology):
    def __init__(self, error: RuntimeError) -> None:
        super().__init__()
        self.error = error

    async def _run(self, *args: str) -> str:
        output = await super()._run(*args)
        if args == ("ip", "addr", "replace", "100.64.0.1/32", "dev", "lo"):
            raise self.error
        return output


def test_room_worker_id_uses_xdist_worker_not_room_size() -> None:
    assert TopologyManager._parse_worker_index("0-room-3") != 3
    assert TopologyManager._parse_worker_index("7-room-3") != 3
    assert TopologyManager._parse_worker_index("3-room-20") != 20


def test_room_workers_generate_distinct_interface_names() -> None:
    first_gateway, first_client = TopologyManager._interface_names(
        TopologyManager._parse_worker_index("0-room-3"),
        0,
    )
    second_gateway, second_client = TopologyManager._interface_names(
        TopologyManager._parse_worker_index("1-room-3"),
        0,
    )

    assert first_gateway != second_gateway
    assert first_client != second_client
    assert len(first_gateway) <= 15
    assert len(first_client) <= 15


def test_room_twenty_addresses_are_valid_private_30s() -> None:
    worker_index = TopologyManager._parse_worker_index("3-room-20")

    for index in range(20):
        gateway_ip, client_ip = TopologyManager._client_addresses(
            worker_index,
            20,
            index,
        )
        gateway = ipaddress.ip_interface(f"{gateway_ip}/30")
        client = ipaddress.ip_interface(f"{client_ip}/30")

        assert gateway.network == client.network
        assert gateway.ip in CLIENT_NETWORK
        assert client.ip in CLIENT_NETWORK


def test_parallel_topologies_do_not_collide_or_leave_client_network() -> None:
    interfaces: set[str] = set()
    networks: set[ipaddress.IPv4Network | ipaddress.IPv6Network] = set()
    relay_ip = ipaddress.ip_address(TopologyManager._CANONICAL_RELAY_IP)

    # The default worker count, with the pair fixture and every room fixture size.
    for room_size in (2, 3, 4, 20):
        for worker in range(16):
            worker_id = str(worker) if room_size == 2 else f"{worker}-room-{room_size}"
            worker_index = TopologyManager._parse_worker_index(worker_id)
            for index in range(room_size):
                gateway_iface, client_iface = TopologyManager._interface_names(
                    worker_index,
                    index,
                )
                gateway_ip, client_ip = TopologyManager._client_addresses(
                    worker_index,
                    room_size,
                    index,
                )
                gateway = ipaddress.ip_interface(f"{gateway_ip}/30")
                client = ipaddress.ip_interface(f"{client_ip}/30")

                assert gateway.network == client.network
                assert gateway.network.subnet_of(CLIENT_NETWORK)
                assert relay_ip not in gateway.network
                assert gateway.network not in networks
                assert gateway_iface not in interfaces
                assert client_iface not in interfaces

                networks.add(gateway.network)
                interfaces.update((gateway_iface, client_iface))


def test_given_two_nested_clients_when_topology_starts_then_it_probes_forwarded_reachability() -> None:
    topology = RecordingTopology()

    asyncio.run(
        topology.setup(
            num_clients=2,
            profile=NetworkProfile("satellite", 350, 150, 8, True, 0),
        )
    )

    ping_commands = [command for command in topology.commands if "ping" in command]
    assert len(ping_commands) == 1
    assert ping_commands[0] == (
        "ip",
        "netns",
        "exec",
        "ns-0-cli-0",
        "ping",
        "-c",
        "1",
        "-W",
        "4",
        "100.80.0.6",
    )

    ping_index = topology.commands.index(ping_commands[0])
    route_checks = [command for command in topology.commands if command[:3] == ("ip", "route", "get")]
    assert route_checks == [
        ("ip", "route", "get", "100.80.0.2"),
        ("ip", "route", "get", "100.80.0.6"),
    ]
    assert all(topology.commands.index(check) < ping_index for check in route_checks)
    profile_index = topology.commands.index(("apply-profile", "ns-0-cli-0"))
    assert ping_index < profile_index


def test_given_transient_forwarding_ping_failure_when_setup_retries_then_it_recovers_before_profiles(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    sleep_delays: list[float] = []

    async def record_sleep(delay: float) -> None:
        sleep_delays.append(delay)

    monkeypatch.setattr("harness.topology.asyncio.sleep", record_sleep)
    topology = FailingForwardingTopology([RuntimeError("transient forwarding failure")])

    asyncio.run(
        topology.setup(
            num_clients=2,
            profile=NetworkProfile("satellite", 350, 150, 8, True, 0),
        )
    )

    ping_commands = [command for command in topology.commands if "ping" in command]
    assert len(ping_commands) == 2
    assert sleep_delays == [5]
    assert topology.commands.index(("apply-profile", "ns-0-cli-0")) > topology.commands.index(
        ping_commands[-1]
    )


def test_given_three_forwarding_ping_failures_when_setup_exhausts_retries_then_it_raises_final_error_and_retains_live_state(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    sleep_delays: list[float] = []

    async def record_sleep(delay: float) -> None:
        sleep_delays.append(delay)

    monkeypatch.setattr("harness.topology.asyncio.sleep", record_sleep)
    final_error = RuntimeError("final forwarding failure")
    topology = FailingForwardingTopology(
        [
            RuntimeError("first forwarding failure"),
            RuntimeError("second forwarding failure"),
            final_error,
        ]
    )

    with pytest.raises(RuntimeError) as failure:
        asyncio.run(
            topology.setup(
                num_clients=2,
                profile=NetworkProfile("clean", 0, 0, 0, False, 0),
            )
        )

    assert failure.value is final_error
    assert len([command for command in topology.commands if "ping" in command]) == 3
    assert sleep_delays == [5, 5]
    assert topology.teardown_calls == 0
    assert topology.client_namespaces == ["ns-0-cli-0", "ns-0-cli-1"]
    assert topology._root_ifaces == ["vr0_0", "vr0_1"]
    assert topology._client_ifaces == {
        "ns-0-cli-0": "vc0_0",
        "ns-0-cli-1": "vc0_1",
    }


def test_given_non_ping_setup_failure_when_setup_raises_then_it_does_not_retry(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    sleep_delays: list[float] = []

    async def record_sleep(delay: float) -> None:
        sleep_delays.append(delay)

    monkeypatch.setattr("harness.topology.asyncio.sleep", record_sleep)
    setup_error = RuntimeError("relay address setup failure")
    topology = FailingSetupCommandTopology(setup_error)

    with pytest.raises(RuntimeError) as failure:
        asyncio.run(
            topology.setup(
                num_clients=2,
                profile=NetworkProfile("clean", 0, 0, 0, False, 0),
            )
        )

    assert failure.value is setup_error
    assert topology.commands == [
        ("ip", "addr", "replace", "100.64.0.1/32", "dev", "lo")
    ]
    assert sleep_delays == []


def test_discovery_host_override_uses_slirp_gateway_for_all_services(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("TELEPATHY_DISCOVERY_HOST", "192.0.2.2")
    topology = TopologyManager()
    topology._gateway_ips["ns-0-cli-0"] = "100.80.0.1"

    assert topology.relay_url("ns-0-cli-0") == "http://192.0.2.2:3340"
    assert topology.dns_endpoint("ns-0-cli-0") == "192.0.2.2:5300"
    assert topology.pkarr_relay("ns-0-cli-0") == "http://192.0.2.2:8080/pkarr"


def test_without_discovery_host_override_privileged_topology_uses_host_gateways(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.delenv("TELEPATHY_DISCOVERY_HOST", raising=False)
    topology = TopologyManager()
    topology._gateway_ips["ns-0-cli-0"] = "100.80.0.1"

    assert topology.relay_url("ns-0-cli-0") == "http://100.64.0.1:3340"
    assert topology.dns_endpoint("ns-0-cli-0") == "100.80.0.1:5300"
    assert topology.pkarr_relay("ns-0-cli-0") == "http://100.80.0.1:8080/pkarr"


def test_given_forwarding_probe_failure_when_setup_raises_then_live_state_remains_for_capture(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    async def record_sleep(delay: float) -> None:
        _ = delay

    monkeypatch.setattr("harness.topology.asyncio.sleep", record_sleep)
    topology = FailingForwardingTopology()

    with pytest.raises(RuntimeError) as failure:
        asyncio.run(
            topology.setup(
                num_clients=2,
                profile=NetworkProfile("clean", 0, 0, 0, False, 0),
            )
        )

    assert topology.teardown_calls == 0
    assert topology.client_namespaces == ["ns-0-cli-0", "ns-0-cli-1"]
    assert topology._root_ifaces == ["vr0_0", "vr0_1"]
    assert topology._client_ifaces == {
        "ns-0-cli-0": "vc0_0",
        "ns-0-cli-1": "vc0_1",
    }
    assert "stdout: ping probe output" in str(failure.value)
    assert "stderr: ping probe failure" in str(failure.value)


def _setup_worker_zero_behind_runner_uplink(host_routes: tuple[str, ...]) -> dict[str, str]:
    """Runs worker 0's topology setup behind a CI runner's uplink, in private namespaces."""
    if os.geteuid() != 0 or shutil.which("unshare") is None:
        pytest.skip("real-kernel topology check needs root (CI or the user-namespace runner)")

    dhcp_route = f"via {_RUNNER_GATEWAY} dev uplink0 proto dhcp metric 100"
    outer_namespace = [
        "mount --make-rprivate /",
        "mkdir -p /run/netns",
        "mount -t tmpfs tmpfs /run/netns",
        "ip link set lo up",
        "sysctl -qw net.ipv4.ip_forward=1",
        "ip link add uplink0 type dummy",
        f"ip addr add {_RUNNER_UPLINK_ADDRESS} dev uplink0",
        "ip link set uplink0 up",
        f"ip route add default {dhcp_route}",
        *(f"ip route add {route} {dhcp_route}" for route in host_routes),
        "iptables -P FORWARD DROP",
        'exec "$0" -c "$1" "$2"',
    ]
    result = subprocess.run(
        [
            "unshare",
            "--net",
            "--mount",
            "sh",
            "-ec",
            "\n".join(outer_namespace),
            sys.executable,
            _WORKER_ZERO_SETUP,
            str(SYSTEM_TEST_ROOT),
        ],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout.strip().splitlines()[-1])


def test_given_cloud_runner_dhcp_host_routes_when_worker_zero_topology_starts_then_clients_reach_each_other() -> None:
    assert _setup_worker_zero_behind_runner_uplink(_RUNNER_DHCP_HOST_ROUTES) == {"setup": "ok"}


def test_given_host_route_inside_client_network_when_topology_starts_then_setup_names_route_before_probing() -> None:
    outcome = _setup_worker_zero_behind_runner_uplink(("100.80.0.2",))

    assert outcome["setup"] == "failed"
    error = outcome["error"]
    assert error.startswith(f"host routes overlap topology client network {CLIENT_NETWORK}")
    assert "100.80.0.2 should use vr0_0" in error
    assert f"100.80.0.2 via {_RUNNER_GATEWAY} dev uplink0" in error
    assert "100.80.0.6" not in error
    assert "ping" not in error

@pytest.mark.parametrize(
    ("worker_id", "index"),
    [
        ("master", 0),
        ("main", 0),
        ("gw7", 7),
        ("7", 7),
        ("gw0-room-3", 768),
        ("gw15-room-3", 783),
        ("0-room-20", 5120),
    ],
)
def test_worker_id_decides_the_topology_numbers(worker_id: str, index: int) -> None:
    assert TopologyManager(worker_id=worker_id)._worker_index == index


def test_client_beyond_the_client_network_is_refused() -> None:
    subnets = CLIENT_NETWORK.num_addresses // 4

    assert TopologyManager._client_addresses(subnets - 1, 1, 0) == (
        "100.95.255.253",
        "100.95.255.254",
    )
    with pytest.raises(ValueError, match="exceeds 100.80.0.0/12 capacity"):
        TopologyManager._client_addresses(subnets, 1, 0)


async def test_failed_command_stops_the_setup_and_shows_its_output() -> None:
    topology = TopologyManager()
    script = "echo to-stdout; echo caf\\\\xe9 >&2; exit 3"

    assert await topology._run("bash", "-c", "echo zoë") == "zoë\n"
    with pytest.raises(RuntimeError, match="command failed: bash -c") as failed:
        await topology._run("bash", "-c", script)
    assert "stdout: to-stdout\n" in str(failed.value)
    assert "stderr: caf" in str(failed.value)


async def test_refused_rule_stops_the_setup_unless_it_may_be_missing(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    iptables = tmp_path / "iptables"
    iptables.write_text('#!/bin/sh\necho "no chain $2" >&2\n[ "$1" = -S ]\n', encoding="utf-8")
    iptables.chmod(0o755)
    monkeypatch.setenv("PATH", f"{tmp_path}:{os.environ['PATH']}")
    topology = TopologyManager()

    assert await topology._iptables("-S", "FORWARD") == 0
    assert await topology._iptables("-D", "FORWARD", check=False) == 1
    with pytest.raises(RuntimeError, match="iptables -I FORWARD\n.*\nstderr: no chain FORWARD"):
        await topology._iptables("-I", "FORWARD")
