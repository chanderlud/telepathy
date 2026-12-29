"""Runs the topology against the kernel, in a network namespace of its own.

The scenarios connect on any network that works at all, so they cannot show a rule, an
address or a loss that is missing.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from pathlib import Path

import pytest

SYSTEM_TEST_ROOT = Path(__file__).resolve().parents[1]

pytestmark = pytest.mark.skipif(os.geteuid() != 0, reason="needs root to create namespaces")

CHECKS = r'''
import asyncio, json, re, socket, subprocess, sys
sys.path.insert(0, sys.argv[1])
from harness.topology import NetworkProfile, TopologyManager

CLEAN = NetworkProfile("clean", 0, 0, 0.0, False, 0)


def sh(*command, namespace=None):
    prefix = ["ip", "netns", "exec", namespace] if namespace else []
    return subprocess.run([*prefix, *command], capture_output=True, text=True)


def pings(source, address):
    result = sh("ping", "-c", "3", "-i", "0.2", "-W", "1", address, namespace=source)
    return result.stdout.count("bytes from")


def state():
    return {
        "namespaces": sorted(line.split()[0] for line in sh("ip", "netns", "list").stdout.splitlines()),
        "links": sorted(name.split("@")[0] for name in
                        (line.split(": ")[1] for line in sh("ip", "-o", "link").stdout.splitlines())),
        "rules": sh("iptables", "-S", "FORWARD").stdout.splitlines(),
    }


SERVER = """
import socket
server = socket.create_server(("0.0.0.0", 4433))
print("listening", flush=True)
while True:
    connection, _ = server.accept()
    connection.sendall(b"hello")
"""
CLIENT = """
import socket, sys
try:
    connection = socket.create_connection((sys.argv[1], 4433), timeout=3)
    print(connection.recv(5).decode())
except OSError as error:
    print(type(error).__name__)
"""


def dials(source, address):
    return sh(sys.executable, "-c", CLIENT, address, namespace=source).stdout.strip()


async def main():
    # Docker leaves a host with this policy.
    sh("iptables", "-P", "FORWARD", "DROP")
    before = state()
    found = {"before": before}
    topology = TopologyManager(worker_id="gw7")
    await topology.setup(num_clients=3, profile=CLEAN)
    first, second, third = topology.client_namespaces
    addresses = [TopologyManager._client_addresses(7, 3, index) for index in range(3)]
    found["created"] = state()
    found["clean qdisc"] = sh(
        "tc", "qdisc", "show", "dev", topology._client_ifaces[first], namespace=first
    ).stdout
    found["relay alias"] = sh("ip", "-o", "addr", "show", "dev", "lo").stdout.count(" 100.64.0.1/32 ")
    found["reaches"] = {
        "peer": pings(first, addresses[2][1]),
        "back": pings(third, addresses[0][1]),
        "relay": pings(second, "100.64.0.1"),
        "own loopback": pings(first, "127.0.0.1"),
    }
    found["macs"] = [
        sh("cat", f"/sys/class/net/{name}/address").stdout.strip() for name in topology._root_ifaces
    ] + [
        sh("cat", f"/sys/class/net/{topology._client_ifaces[name]}/address", namespace=name).stdout.strip()
        for name in topology.client_namespaces
    ]

    await topology.cut(first)
    found["cut"] = {
        "sends": pings(first, addresses[1][1]),
        "others": pings(second, addresses[2][1]),
    }
    await topology.restore(first)
    found["restored"] = pings(first, addresses[1][1])

    server = subprocess.Popen(["ip", "netns", "exec", second, sys.executable, "-c", SERVER],
                              stdout=subprocess.PIPE, text=True)
    server.stdout.readline()
    found["tcp"] = [dials(first, addresses[1][1])]
    await topology.reset_tcp(first)
    found["tcp"].append(dials(first, addresses[1][1]))
    found["ping while tcp is reset"] = pings(first, addresses[1][1])
    await topology.allow_tcp(first)
    found["tcp"].append(dials(first, addresses[1][1]))
    server.kill()
    server.wait()

    # A run that was killed leaves its state behind. The next one with the same names
    # starts over, and removes every copy of its rules.
    rule = ("FORWARD", "-i", topology._root_ifaces[0], "-j", "ACCEPT")
    for _ in range(2):
        sh("iptables", "-A", *rule)
    # A run killed before it moved an interface leaves both ends of it on the host.
    sh("ip", "link", "add", "vr9_0", "type", "veth", "peer", "name", "vc9_0")
    interrupted = TopologyManager(worker_id="gw9")
    await interrupted.setup(num_clients=1, profile=CLEAN)
    await interrupted.teardown()
    again = TopologyManager(worker_id="gw7")
    await again.setup(num_clients=3, profile=CLEAN)
    found["set up again"] = state()
    found["reaches again"] = pings(first, addresses[2][1])
    await again.teardown()
    found["after"] = state()
    found["forgotten"] = [again.client_namespaces, again._root_ifaces, again.dns_endpoint(first)]

    shaped = {}
    for name, profile in {
        "loss only": NetworkProfile("loss", 0, 0, 100.0, False, 0),
        "delay only": NetworkProfile("delay", 40, 0, 0.0, False, 0),
        "bursts": NetworkProfile("bursts", 30, 10, 5.0, True, 0),
    }.items():
        lossy = TopologyManager(worker_id="gw8")
        await lossy.setup(num_clients=1, profile=profile)
        [client] = lossy.client_namespaces
        gateway, _ = TopologyManager._client_addresses(8, 1, 0)
        shown = sh("tc", "qdisc", "show", "dev", lossy._client_ifaces[client], namespace=client).stdout
        shaped[name] = {
            # Newer versions of tc also print the seed of the random loss.
            "qdisc": re.sub(r" seed \d+$", "", " ".join(shown.split("limit 1000")[-1].split())),
            "ping": sh("ping", "-c", "4", "-i", "0.2", "-W", "1", gateway, namespace=client).stdout,
        }
        await lossy.teardown()
    found["shaped"] = shaped
    print(json.dumps(found))


asyncio.run(main())
'''


@pytest.fixture(scope="module")
def network() -> dict:
    result = subprocess.run(
        [
            "unshare", "--net", "--mount", "--pid", "--fork", "--kill-child", "--mount-proc",
            "bash", "-c",
            "mount -t tmpfs tmpfs /run && mkdir /run/netns && ip link set lo up"
            " && sysctl -qw net.ipv4.ip_forward=1"
            # The namespace has a host's /sys otherwise, with the interfaces of the host.
            " && mount -t sysfs sysfs /sys && exec \"$@\"",
            "network", sys.executable, "-c", CHECKS, str(SYSTEM_TEST_ROOT),
        ],
        # The user-namespace launcher names a host that replaces the topology's own.
        env={name: value for name, value in os.environ.items() if name != "TELEPATHY_DISCOVERY_HOST"},
        capture_output=True,
        text=True,
        timeout=200,
    )  # fmt: skip
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


def test_setup_connects_the_clients_and_the_relay(network: dict) -> None:
    created = network["created"]
    assert created["namespaces"] == ["ns-gw7-cli-0", "ns-gw7-cli-1", "ns-gw7-cli-2"]
    assert created["links"] == ["lo", "vr7_0", "vr7_1", "vr7_2"]
    assert created["rules"][0] == "-P FORWARD DROP"
    assert sorted(created["rules"][1:]) == sorted(
        f"-A FORWARD {direction} vr7_{index} -j ACCEPT"
        for index in range(3)
        for direction in ("-i", "-o")
    )
    assert network["relay alias"] == 1
    assert network["reaches"] == {"peer": 3, "back": 3, "relay": 3, "own loopback": 3}


def test_every_interface_has_a_mac_address_of_its_own(network: dict) -> None:
    macs = network["macs"]
    assert len(set(macs)) == 6
    # Unicast and locally administered, so that udev leaves it alone.
    assert all(re.fullmatch(r"02(:[0-9a-f]{2}){5}", mac) for mac in macs), macs


def test_cut_drops_what_one_client_sends_until_it_is_restored(network: dict) -> None:
    assert network["cut"] == {"sends": 0, "others": 3}
    assert network["restored"] == 3


def test_reset_tcp_refuses_connections_and_nothing_else(network: dict) -> None:
    assert network["tcp"] == ["hello", "ConnectionRefusedError", "hello"]
    assert network["ping while tcp is reset"] == 3


def test_setup_replaces_what_a_killed_run_left_and_teardown_removes_all(network: dict) -> None:
    assert network["set up again"]["namespaces"] == network["created"]["namespaces"]
    assert network["set up again"]["links"] == network["created"]["links"]
    assert sorted(network["set up again"]["rules"]) == sorted(network["created"]["rules"])
    assert network["reaches again"] == 3
    assert network["after"] == network["before"]
    assert network["forgotten"] == [[], [], "127.0.0.1:5300"]


def test_profile_reaches_the_interface_of_the_client(network: dict) -> None:
    shaped = network["shaped"]
    assert "netem" not in network["clean qdisc"]
    # Without the correlation that belongs to a profile with bursts.
    assert shaped["loss only"]["qdisc"] == "loss 100%", shaped
    assert " 0 received" in shaped["loss only"]["ping"]
    assert shaped["delay only"]["qdisc"].startswith("delay 40ms"), shaped
    assert "loss" not in shaped["delay only"]["qdisc"]
    fastest = re.search(r"= ([0-9.]+)/", shaped["delay only"]["ping"])
    assert fastest is not None and 40 <= float(fastest.group(1)) < 80, shaped
    assert shaped["bursts"]["qdisc"].startswith("delay 30ms 10ms loss 5% 25%"), shaped
