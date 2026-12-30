---
title: Keep a System-Test Scenario From Passing by Accident
date: 2026-12-27
category: docs/solutions/conventions/
module: system-tests
problem_type: test_failure
component: testing_framework
severity: medium
symptoms:
  - "A scenario with a misspelled expect_event passes"
  - "expect_absent passes although the forbidden event is in the transcript"
  - "The suite passes with a topology that applies no network profile"
  - "reset_tcp stalls the connections it is meant to reset"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - system-tests/harness/scenario.py
  - system-tests/harness/topology.py
  - system-tests/tests/harness/scenario/
  - system-tests/tests/harness/test_live_topology.py
  - system-tests/tests/harness/test_network.py
tags: [system-tests, scenario-runner, harness, mutation-testing]
---

# Keep a System-Test Scenario From Passing by Accident

Findings MS-TOOLING-08 to 11, 17, 37, 42 and 49 in the [tooling record](../../findings/2026-12-27-mutation-stress-campaign/tooling.md).

## Solution

- `ScenarioRunner.check` runs before the first step and refuses what `run` would skip: an
  unknown key, a step without an action, a send without `expect_ack`, an event
  expectation with an unknown field, and a scenario without steps.
- The window of `expect_absent` begins behind the last event the scenario waited for on
  that actor, or at its last command. It used to begin at the number of lines read when the
  step got to it, which left out an event read together with the awaited one.
- `expect_ack` resolves variables in a plain send step, as it did in a concurrent one.
- Two tests in `test_live_topology.py` look at the network itself: one compares each client's `tc` state and the ping
  time with the profile, and one checks that teardown removes the namespaces, links and
  forwarding rules that setup created.
- `test_network.py` runs the topology against the kernel in a network namespace of its own,
  because a scenario connects on any network that works at all. It found that `reset_tcp`
  rejected every TCP packet, also the resets that the rule makes the kernel send, so the
  peer's connection stalled. The rule now leaves packets with the RST flag alone.

## How to check a harness change

A test of `expect_absent` needs other output in front of the forbidden event: the reply to
the step's own command, an event of another type, and an event of the forbidden type with
other fields. A runner that stops its scan at any of them passes every test in which the
forbidden event comes first.


Break a scenario on purpose and run it through the launcher. Each of these failed with
exit status 1 and a `debug.json`: a status that cannot arrive, the opposite expected ack,
and `expect_absent` for an event that does arrive.
