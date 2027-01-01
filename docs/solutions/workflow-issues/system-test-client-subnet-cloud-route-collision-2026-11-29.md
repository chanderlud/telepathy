---
title: System Test Client Subnets Collided With Cloud Runner Routes
date: 2026-11-29
category: workflow-issues
module: system test harness
problem_type: workflow_issue
component: testing_framework
severity: high
applies_when:
  - "A system-test setup fails on the client-to-client forwarding ping"
  - "Every test on one xdist worker fails in setup while other workers pass"
  - "Choosing addresses for system-test namespaces, veths, or loopback aliases"
related_components:
  - "system-tests/harness/topology.py"
  - "system-tests/harness/namespace_runner.py"
  - "system-tests/tests/harness/test_topology.py"
tags: [system-tests, network-topology, routing, ci, flaky-tests, forwarding]
---

# System Test Client Subnets Collided With Cloud Runner Routes

## Context

Issue #108: on some CI sweeps every pair test on xdist worker 0 failed in setup
with `ip netns exec ns-0-cli-0 ping -c 1 -W 4 10.0.0.6`, on every retry. Other
workers and other sweeps passed.

The topology snapshots saved next to `setup-error.txt` showed the cause in
`routes.txt`. AWS-backed GitHub runners sit in a VPC such as `10.0.128.0/20`,
and DHCP installs a host route to the VPC resolver at the VPC base plus two:

```text
10.0.0.2 via 10.0.128.1 dev enp39s0 proto dhcp src 10.0.137.67 metric 100
```

The harness used to carve client `/30` subnets from `10.0.0.0/8`, so worker 0's
first client was `10.0.0.2`. The DHCP `/32` beat the veth's connected `/30`,
and replies to that client left through the runner NIC. Azure-backed runners
(`eth0` in `10.1.0.0/16`, host routes to `168.63.129.16` and
`169.254.169.254`) never hit it, which is why only some sweeps failed. Retrying
or rerunning cannot help: the route lasts for the whole job.

## Guidance

- Keep test client subnets out of `10.0.0.0/8` and other ranges that runner
  infrastructure may use. Clients now come from `CLIENT_NETWORK =
  100.80.0.0/12`, with the relay alias `192.168.253.1`. The local runner
  masquerades the same constant through Slirp.
- `TopologyManager.setup` runs `ip route get` for every client address before
  the forwarding ping and fails with the conflicting route when one is not
  routed to its own veth. A future collision reports the exact route in
  `setup-error.txt` instead of a bare ping timeout.
- When a setup failure repeats on one worker, read the run's `routes.txt`,
  `addresses.txt`, and `forwarding.txt` before adding retries or rerun
  patterns.

## Verification

`test_topology.py` runs real worker-0 setup inside `unshare --net --mount` with
the runner uplink reproduced (FORWARD DROP, DHCP default route, and the AWS and
Azure DHCP host routes). Against the old `10.0.0.0/8` plan it fails with the
exact CI error; with `CLIENT_NETWORK` it passes. A second case puts a host route
inside `CLIENT_NETWORK` and expects the route check to name it before any ping.
These tests need root, so they run in privileged CI and the user-namespace
runner and skip elsewhere.
