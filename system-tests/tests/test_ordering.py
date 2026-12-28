from __future__ import annotations

from inspect import unwrap
from types import SimpleNamespace

import pytest

import conftest as system_conftest
from harness.topology import NetworkProfile, TopologyManager


def test_seeded_shuffle_is_deterministic() -> None:
    items = [f"item-{index}" for index in range(20)]
    first = items.copy()
    second = items.copy()

    system_conftest._seeded_shuffle(first, "seed-alpha")
    system_conftest._seeded_shuffle(second, "seed-alpha")

    assert first == second


def test_seeded_shuffle_changes_with_seed() -> None:
    items_alpha = [f"item-{index}" for index in range(20)]
    items_beta = [f"item-{index}" for index in range(20)]

    system_conftest._seeded_shuffle(items_alpha, "seed-alpha")
    system_conftest._seeded_shuffle(items_beta, "seed-beta")

    assert items_alpha != items_beta


def test_report_header_shows_seed() -> None:
    config = SimpleNamespace(_system_test_order_seed="seed-alpha")

    assert system_conftest.pytest_report_header(config) == [
        "system_test_order_seed=seed-alpha"
    ]


def test_debug_artifact_payload_includes_order_seed() -> None:
    report = SimpleNamespace(longreprtext="boom")

    payload = system_conftest._build_debug_artifact_payload(
        nodeid="test_node",
        failed=True,
        setup_report=report,
        call_report=report,
        teardown_error=None,
        funcargs={},
        order_seed="seed-alpha",
    )

    assert payload["system_test_order_seed"] == "seed-alpha"


def _attempt(nodeid: str, when: str, outcome: str, message: str = "") -> SimpleNamespace:
    """One phase of one attempt, as pytest and pytest-rerunfailures report it."""
    return SimpleNamespace(
        nodeid=nodeid,
        when=when,
        outcome=outcome,
        failed=outcome == "failed",
        skipped=outcome == "skipped",
        longrepr=SimpleNamespace(reprcrash=SimpleNamespace(message=message)),
        longreprtext=message,
        user_properties=[],
    )


def test_outcomes_tell_flaky_failed_skipped_and_passed_tests_apart(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    for name in ("RERUN_COUNTS", "RERUN_REASONS", "FINAL_OUTCOMES"):
        monkeypatch.setattr(system_conftest, name, {})
    attempts = [
        ("tests/a.py::test_passes", "setup", "passed"),
        ("tests/a.py::test_passes", "call", "passed"),
        ("tests/a.py::test_passes", "teardown", "passed"),
        ("tests/b.py::test_flaky", "call", "rerun", "AssertionError: no Connected in 20s\nmore"),
        ("tests/b.py::test_flaky", "setup", "rerun", "\n\nOSError: [Errno 11] EAGAIN"),
        ("tests/b.py::test_flaky", "setup", "passed"),
        ("tests/b.py::test_flaky", "call", "passed"),
        ("tests/c.py::test_fails", "call", "rerun", "first"),
        ("tests/c.py::test_fails", "call", "rerun", "second"),
        ("tests/c.py::test_fails", "call", "failed", "third"),
        ("tests/d.py::test_teardown_fails", "call", "passed"),
        ("tests/d.py::test_teardown_fails", "teardown", "failed", "CLI processes outlived their test"),
        ("tests/e.py::test_skips", "setup", "skipped"),
        ("tests/f.py::test_setup_fails", "setup", "failed", ""),
    ]
    for attempt in attempts:
        system_conftest.pytest_runtest_logreport(_attempt(*attempt))

    outcomes = system_conftest.build_test_outcomes("seed-7")

    assert outcomes["order_seed"] == "seed-7"
    assert outcomes["counts"] == {"passed": 1, "flaky": 1, "failed": 3, "skipped": 1}
    assert outcomes["tests"] == [
        {
            "nodeid": "tests/a.py::test_passes",
            "outcome": "passed",
            "failed_attempts": 0,
            "failure_reasons": [],
        },
        {
            "nodeid": "tests/b.py::test_flaky",
            "outcome": "flaky",
            "failed_attempts": 2,
            "failure_reasons": [
                "call: AssertionError: no Connected in 20s",
                "setup: OSError: [Errno 11] EAGAIN",
            ],
        },
        {
            "nodeid": "tests/c.py::test_fails",
            "outcome": "failed",
            "failed_attempts": 3,
            "failure_reasons": ["call: first", "call: second", "call: third"],
        },
        {
            "nodeid": "tests/d.py::test_teardown_fails",
            "outcome": "failed",
            "failed_attempts": 1,
            "failure_reasons": ["teardown: CLI processes outlived their test"],
        },
        {
            "nodeid": "tests/e.py::test_skips",
            "outcome": "skipped",
            "failed_attempts": 0,
            "failure_reasons": [],
        },
        {
            "nodeid": "tests/f.py::test_setup_fails",
            "outcome": "failed",
            "failed_attempts": 1,
            "failure_reasons": ["setup: no failure message"],
        },
    ]


def test_outcomes_count_a_test_that_only_reran_as_failed(monkeypatch: pytest.MonkeyPatch) -> None:
    # A worker that died left no final report for the test.
    for name in ("RERUN_COUNTS", "RERUN_REASONS", "FINAL_OUTCOMES"):
        monkeypatch.setattr(system_conftest, name, {})
    long_message = "x" * 400
    system_conftest.pytest_runtest_logreport(
        _attempt("tests/g.py::test_worker_died", "call", "rerun", long_message)
    )

    outcomes = system_conftest.build_test_outcomes(None)

    assert outcomes == {
        "order_seed": None,
        "counts": {"failed": 1},
        "tests": [
            {
                "nodeid": "tests/g.py::test_worker_died",
                "outcome": "failed",
                "failed_attempts": 1,
                "failure_reasons": ["call: " + "x" * 300],
            }
        ],
    }


@pytest.mark.parametrize(
    ("raw", "workers"),
    [(None, 16), ("", 16), ("  ", 16), ("0", 0), ("4", 4), (" 12 ", 12)],
)
def test_worker_count_comes_from_the_environment(raw: str | None, workers: int) -> None:
    environment = {} if raw is None else {"SYSTEM_TEST_WORKERS": raw}

    assert system_conftest.system_test_workers(environment) == workers


@pytest.mark.parametrize("raw", ["-1", "four", "1.5"])
def test_worker_count_that_is_not_a_count_is_refused(raw: str) -> None:
    with pytest.raises(pytest.UsageError, match="SYSTEM_TEST_WORKERS must be a non-negative integer"):
        system_conftest.system_test_workers({"SYSTEM_TEST_WORKERS": raw})


def test_artifact_folder_name_keeps_only_safe_characters() -> None:
    assert (
        system_conftest._sanitize_nodeid("tests/test_rooms.py::test_zoë joins[iter-0-wan]")
        == "tests_test_rooms.py__test_zoë_joins_iter-0-wan_"
    )


def test_debug_artifact_payload_keeps_the_network_and_every_actor(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    # The user-namespace launcher names a host that replaces the topology's own.
    monkeypatch.delenv("TELEPATHY_DISCOVERY_HOST", raising=False)

    def actor(name: str) -> SimpleNamespace:
        return SimpleNamespace(
            stdout_lines=lambda: [{"type": "ready", "name": name}], stderr_lines=lambda: [name]
        )

    topology = TopologyManager()
    topology.client_namespaces = ["ns-0-cli-0"]
    topology._gateway_ips = {"ns-0-cli-0": "100.80.0.1"}
    no_report = SimpleNamespace(longreprtext="")

    def payload(failed: bool = True, **fixtures: object) -> dict:
        return system_conftest._build_debug_artifact_payload(
            nodeid="test_node",
            failed=failed,
            setup_report=None,
            call_report=no_report,
            teardown_error=OSError("left a rule"),
            funcargs=fixtures,
            order_seed="seed-alpha",
        )

    # The room fixtures give their actors in a group, the pair fixture in a dict.
    room = SimpleNamespace(actors={"zoë": actor("zoë"), "bob": actor("bob")})
    failed = payload(
        profile=NetworkProfile("wan", 80, 20, 0.2, False, 101),
        topology=topology,
        cli_pair={"alice": actor("alice")},
        room_cli_three=room,
        room_cli_four=room,
        room_cli_twenty=room,
    )

    transcript = lambda name: {"stdout": [{"type": "ready", "name": name}], "stderr": [name]}
    assert failed["reports"] == {"setup": "", "call": "", "teardown": "OSError: left a rule\n"}
    assert failed["profile"] == {
        "name": "wan", "delay_ms": 80, "jitter_ms": 20, "loss_pct": 0.2, "burst_loss": False,
        "seed": 101,
    }  # fmt: skip
    assert failed["topology"] == {
        "client_namespaces": ["ns-0-cli-0"],
        "discovery": {
            "ns-0-cli-0": {
                "relay_url": "http://100.64.0.1:3340",
                "dns_endpoint": "100.80.0.1:5300",
                "dns_origin_domain": "dns.iroh.test.",
                "pkarr_relay": "http://100.80.0.1:8080/pkarr",
            }
        },
    }
    assert failed["cli_pair"] == {"alice": transcript("alice")}
    for fixture in ("room_cli_three", "room_cli_four", "room_cli_twenty"):
        assert failed[fixture] == {"zoë": transcript("zoë"), "bob": transcript("bob")}
    assert "room_cli_four" not in payload(room_cli_four="not a group")
    assert payload(failed=False).keys() == {"nodeid", "failed", "reports"}


@pytest.mark.parametrize(
    ("worker", "tag"),
    [(None, "0"), ("", "0"), ("master", "0"), ("gw0", "0"), ("gw15", "15"), ("main", "0")],
)
def test_worker_tag_keeps_the_topologies_of_two_workers_apart(
    monkeypatch: pytest.MonkeyPatch, worker: str | None, tag: str
) -> None:
    monkeypatch.delenv("PYTEST_XDIST_WORKER", raising=False)
    if worker is not None:
        monkeypatch.setenv("PYTEST_XDIST_WORKER", worker)

    assert unwrap(system_conftest.worker_tag)() == tag
