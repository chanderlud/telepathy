from __future__ import annotations

import asyncio

import pytest

from harness.process import CliProcess
from harness.scenario import ScenarioRunner


class _FakeActor(CliProcess):
    def __init__(self, messages: list[dict]) -> None:
        self.messages = messages

    def stdout_lines(self) -> list[dict]:
        return list(self.messages)

    def stderr_lines(self) -> list[str]:
        return []

    async def send(self, command: dict) -> dict:
        _ = command
        self.messages.append(
            {"kind": "event", "type": "forbidden", "source": "send"}
        )
        return {"kind": "ack", "ok": True}


def test_matches_subset_accepts_tagged_enum_alternatives() -> None:
    runner = ScenarioRunner()

    assert runner._matches_subset(
        ["Connecting", "Connected"], {"Connected": {"peer_id": "peer-alpha"}}
    )
    assert runner._matches_subset(["Connecting", "Connected"], "Connecting")
    assert not runner._matches_subset(
        ["Connecting", "Connected"], {"Disconnected": {"reason": "closed"}}
    )
    assert runner._matches_subset(["alpha", "beta"], ["beta", "alpha", "gamma"])


@pytest.mark.asyncio
async def test_expect_absent_excludes_prebaseline_events_but_catches_send_event() -> None:
    actor = _FakeActor(
        [{"kind": "event", "type": "forbidden", "source": "old"}]
    )

    with pytest.raises(AssertionError, match='"source": "send"'):
        await ScenarioRunner().run(
            {
                "steps": [
                    {
                        "actor": "alice",
                        "send": {"cmd": "trigger"},
                        "expect_ack": {"ok": True},
                        "expect_absent": {"type": "forbidden", "timeout": 0},
                    }
                ]
            },
            {"alice": actor},
        )


@pytest.mark.asyncio
async def test_expect_absent_fails_for_event_emitted_during_step_observation() -> None:
    actor = _FakeActor([])

    async def append_event_during_window(_window: float) -> None:
        await original_sleep(0)
        actor.messages.append(
            {"kind": "event", "type": "forbidden", "source": "window"}
        )

    original_sleep = asyncio.sleep
    asyncio.sleep = append_event_during_window
    try:
        with pytest.raises(AssertionError, match="unexpected event"):
            await ScenarioRunner().run(
                {
                    "steps": [
                        {
                            "actor": "alice",
                            "expect_absent": {"type": "forbidden", "timeout": 0},
                        }
                    ]
                },
                {"alice": actor},
            )
    finally:
        asyncio.sleep = original_sleep


class _ScriptedActor(CliProcess):
    """Answers each command with the reply and the events written for it."""

    def __init__(
        self,
        replies: dict[str, dict] | None = None,
        events: dict[str, list[dict]] | None = None,
        never_answers: tuple[str, ...] = (),
    ) -> None:
        self.replies = replies or {}
        self.events = events or {}
        self.never_answers = never_answers
        self.sent: list[dict] = []
        self.restarts = 0
        self.identity_peer_id = None
        self._transcript: list[dict] = []
        self._queue: asyncio.Queue[dict] = asyncio.Queue()

    def emit(self, event: dict) -> None:
        event = {"kind": "event", **event}
        self._transcript.append(event)
        self._queue.put_nowait(event)

    def stdout_lines(self) -> list[dict]:
        return list(self._transcript)

    def stderr_lines(self) -> list[str]:
        return ["a line of the stderr trace"]

    async def send(self, command: dict) -> dict:
        self.sent.append(command)
        cmd = command["cmd"]
        if cmd in self.never_answers:
            await asyncio.Event().wait()
        for event in self.events.get(cmd, []):
            self.emit(event)
        reply = {"kind": "ack", "id": f"{cmd}-1", "ok": True} | self.replies.get(cmd, {})
        self._transcript.append(reply)
        return reply

    async def expect_event(self, predicate, timeout: float) -> dict:
        async def next_match() -> dict:
            while True:
                event = await self._queue.get()
                if predicate(event):
                    return event

        return await asyncio.wait_for(next_match(), timeout)

    async def restart(self) -> None:
        self.restarts += 1
        self.identity_peer_id = None


def _steps(*steps: dict) -> dict:
    return {"name": "written in the test", "steps": list(steps)}


async def _run(scenario: dict, variables: dict | None = None, **actors: CliProcess) -> None:
    await ScenarioRunner().run(scenario, actors, initial_variables=variables)


def test_matches_subset_compares_each_shape_of_expectation() -> None:
    matches = ScenarioRunner()._matches_subset
    ended = {"state": {"CallEnded": ["hung up", False]}}

    # A dict is a subset, at every depth.
    assert matches({"ok": True}, {"ok": True, "id": "7"})
    assert not matches({"ok": True}, {"ok": False, "id": "7"})
    assert not matches({"error": "busy"}, {"ok": False})
    assert not matches({"ok": True}, "ok")
    assert matches({"state": {"CallEnded": ["hung up", False]}}, ended)
    assert not matches({"state": {"CallEnded": ["hung up", True]}}, ended)

    # "*" takes any value except null, and a missing key is not a value.
    assert matches({"version": "*"}, {"version": "0.1.0"})
    assert matches({"version": "*"}, {"version": 0})
    assert not matches({"version": "*"}, {"version": None})
    assert not matches({"version": "*"}, {})

    # An empty list is only an empty list.
    assert matches({"members": []}, {"members": []})
    assert not matches({"members": []}, {"members": ["Zoë"]})
    assert not matches({"members": []}, {"members": None})
    # Every listed item is in the list.
    assert not matches(["alpha", "delta"], ["beta", "alpha", "gamma"])
    # One item compares by value, several are alternatives.
    assert matches({"call_id": [3]}, {"call_id": 3})
    assert not matches({"call_id": [3]}, {"call_id": 4})
    assert matches({"call_id": [3, 4]}, {"call_id": 4})
    assert not matches({"call_id": [3, 4]}, {"call_id": 5})
    assert matches({"error": ["busy", "active"]}, {"error": "A call is already active"})
    assert not matches({"error": ["busy", "declined"]}, {"error": "A call is already active"})

    # A string names the variant of a tagged enum.
    assert matches({"status": "Connected"}, {"status": {"Connected": {"relayed": True}}})
    assert not matches({"status": "Connected"}, {"status": {"Connecting": None}})
    assert not matches({"status": "Connected"}, {"status": "Connecting"})
    # One string compares by value, never as a part of the actual one.
    assert not matches({"state": "Ended"}, {"state": "CallEnded"})
    assert not matches({"state": ["Ended"]}, {"state": "CallEnded"})


async def test_send_step_checks_the_ack_and_captures_it() -> None:
    alice = _ScriptedActor(
        replies={"list_devices": {"kind": "result", "data": {"supported": False}}}
    )

    await _run(
        _steps(
            {"actor": "alice", "send": {"cmd": "list_devices"}, "expect_ack": {"kind": "result"}},
            # Reply fields and result data are variables for the steps after it.
            {
                "actor": "alice",
                "send": {
                    "cmd": "echo",
                    "args": {"id": "${alice.id}", "supported": "${alice.supported}"},
                },
                "expect_ack": {"ok": True},
            },
        ),
        alice=alice,
    )

    assert alice.sent[1] == {"cmd": "echo", "args": {"id": "list_devices-1", "supported": False}}


async def test_send_step_fails_on_another_ack() -> None:
    alice = _ScriptedActor(
        replies={"start_call": {"ok": False, "error": "A call is already active"}}
    )

    with pytest.raises(
        AssertionError, match="send expectation failed for actor 'alice'"
    ) as failure:
        await _run(
            _steps({"actor": "alice", "send": {"cmd": "start_call"}, "expect_ack": {"ok": True}}),
            alice=alice,
        )

    message = str(failure.value)
    assert '"error": "A call is already active"' in message
    # The diagnostics carry every actor's output.
    assert "== actor: alice ==" in message and "a line of the stderr trace" in message


async def test_send_step_fails_when_the_cli_does_not_answer() -> None:
    alice = _ScriptedActor(never_answers=("restart_manager",))

    with pytest.raises(
        AssertionError, match=r"send command timed out for actor 'alice' after 0\.1s"
    ):
        await _run(
            _steps(
                {
                    "actor": "alice",
                    "send": {"cmd": "restart_manager"},
                    "send_timeout": 0.1,
                    "expect_ack": {"ok": True},
                }
            ),
            alice=alice,
        )


async def test_expected_ack_can_name_a_variable() -> None:
    alice = _ScriptedActor(
        replies={"start_session": {"ok": False, "error": "unknown peer 5a1f11ff"}}
    )
    step = {
        "actor": "alice",
        "send": {"cmd": "start_session"},
        "expect_ack": {"ok": False, "error": "unknown peer ${bob.peer_id}"},
    }

    await _run(_steps(step), {"bob.peer_id": "5a1f11ff"}, alice=alice)
    with pytest.raises(AssertionError, match="send expectation failed"):
        await _run(_steps(step), {"bob.peer_id": "d51fd0c0"}, alice=alice)


async def test_variables_fill_whole_values_and_parts_of_strings() -> None:
    alice = _ScriptedActor()

    await _run(
        _steps(
            {
                "actor": "alice",
                "send": {
                    "cmd": "join_room",
                    "args": {
                        "members": ["${bob.peer_id}", "peer:${carol.port}"],
                        "wait": "${wait}",
                    },
                },
                "expect_ack": {"ok": True},
            }
        ),
        {"bob.peer_id": "5a1f11ff", "carol.port": 40142, "wait": False},
        alice=alice,
    )

    assert alice.sent == [
        {"cmd": "join_room", "args": {"members": ["5a1f11ff", "peer:40142"], "wait": False}}
    ]


@pytest.mark.parametrize("value", ["${dave.peer_id}", "peer:${dave.peer_id}"])
async def test_missing_variable_fails(value: str) -> None:
    alice = _ScriptedActor()

    with pytest.raises(AssertionError, match="missing scenario variable 'dave.peer_id'"):
        await _run(
            _steps(
                {
                    "actor": "alice",
                    "send": {"cmd": "start_session", "args": {"contact_id": value}},
                    "expect_ack": {"ok": True},
                }
            ),
            alice=alice,
        )
    assert alice.sent == []


async def test_expect_event_waits_for_the_matching_event_and_captures_it() -> None:
    alice = _ScriptedActor(
        events={
            "start_call": [
                {"type": "call_state", "call_id": 3, "state": "Waiting"},
                {"type": "session_status", "peer": "5a1f11ff", "status": "Connecting"},
                {"type": "call_state", "call_id": 4, "state": "Connected"},
            ]
        }
    )

    await _run(
        _steps(
            {
                "actor": "alice",
                "send": {"cmd": "start_call"},
                "expect_ack": {"ok": True},
                "expect_event": {
                    "type": "call_state",
                    "timeout": 1.0,
                    "match": {"state": "Connected"},
                },
            },
            {
                "actor": "alice",
                "send": {"cmd": "end_call", "args": {"call_id": "${alice.call_id}"}},
                "expect_ack": {"ok": True},
            },
        ),
        alice=alice,
    )

    assert alice.sent[1] == {"cmd": "end_call", "args": {"call_id": 4}}


@pytest.mark.parametrize(
    "expectation",
    [
        {"type": "call_state", "timeout": 0.1, "match": {"state": "Connected"}},
        {"type": "accept_call_prompt", "timeout": 0.1, "match": {"call_id": 3}},
    ],
    ids=["another state", "another type"],
)
async def test_expect_event_fails_when_no_event_matches(expectation: dict) -> None:
    alice = _ScriptedActor(
        events={"start_call": [{"type": "call_state", "call_id": 3, "state": "Waiting"}]}
    )

    with pytest.raises(
        AssertionError, match="event expectation failed for actor 'alice'"
    ) as failure:
        await _run(
            _steps(
                {
                    "actor": "alice",
                    "send": {"cmd": "start_call"},
                    "expect_ack": {"ok": True},
                    "expect_event": expectation,
                }
            ),
            alice=alice,
        )

    assert '"state": "Waiting"' in str(failure.value), "the transcript is in the diagnostics"


async def test_expect_absent_passes_when_only_other_events_arrive() -> None:
    ended = {"type": "call_state", "call_id": 3, "state": {"CallEnded": ["", False]}}
    alice = _ScriptedActor(events={"end_call": [ended]})
    alice.emit({"type": "accept_call_prompt", "request_id": "3"})

    await _run(
        _steps(
            {
                "actor": "alice",
                "send": {"cmd": "end_call"},
                "expect_ack": {"ok": True},
                "expect_absent": {"type": "accept_call_prompt", "timeout": 0},
            }
        ),
        alice=alice,
    )


async def test_expect_absent_after_an_event_ignores_what_came_before_it() -> None:
    alice = _ScriptedActor(
        events={
            "end_call": [
                {"type": "statistics", "loss": 4800},
                {"type": "call_state", "call_id": 3, "state": {"CallEnded": ["", False]}},
            ]
        }
    )
    step = {
        "actor": "alice",
        "send": {"cmd": "end_call"},
        "expect_ack": {"ok": True},
        "expect_event": {"type": "call_state", "timeout": 1.0, "match": {"call_id": 3}},
        "expect_absent": {"type": "statistics", "timeout": 0},
    }

    await _run(_steps(step), alice=alice)

    # A sample after the awaited event is inside the window.
    alice.events["end_call"].append({"type": "statistics", "loss": 0})
    with pytest.raises(AssertionError, match="unexpected event for actor 'alice'"):
        await _run(_steps(step), alice=alice)


async def test_expect_absent_after_an_event_does_not_count_that_event() -> None:
    connected = {"type": "call_state", "call_id": 3, "state": "Connected"}
    alice = _ScriptedActor(events={"start_call": [connected]})

    await _run(
        _steps(
            {
                "actor": "alice",
                "send": {"cmd": "start_call"},
                "expect_ack": {"ok": True},
                "expect_event": {"type": "call_state", "timeout": 1.0, "match": {"state": "Connected"}},
                # The call must not connect a second time.
                "expect_absent": {"type": "call_state", "timeout": 0, "match": {"state": "Connected"}},
            }
        ),
        alice=alice,
    )


async def test_expect_absent_finds_the_event_behind_a_reply_and_other_events() -> None:
    class Callee(_ScriptedActor):
        """Emits what happens after the reply to a command."""

        later: list[dict] = []

        async def send(self, command: dict) -> dict:
            reply = await super().send(command)
            for event in self.later:
                self.emit(event)
            return reply

    scenario = _steps(
        {
            "actor": "alice",
            "send": {"cmd": "start_call"},
            "expect_ack": {"ok": True},
            "expect_absent": {"type": "call_state", "timeout": 0, "match": {"state": "CallEnded"}},
        }
    )
    alice = Callee()
    alice.later = [
        {"type": "statistics", "loss": 0},
        {"type": "call_state", "call_id": 3, "state": "Connected"},
    ]

    await _run(scenario, alice=alice)

    alice.later.append({"type": "call_state", "call_id": 3, "state": {"CallEnded": ["", False]}})
    with pytest.raises(AssertionError, match="unexpected event for actor 'alice'"):
        await _run(scenario, alice=alice)


async def test_concurrent_step_sends_to_every_actor_before_any_answers() -> None:
    both_dialed = asyncio.Event()

    class Dialer(_ScriptedActor):
        async def send(self, command: dict) -> dict:
            self.sent.append(command)
            if command["cmd"] != "start_session":
                return {"kind": "ack", "ok": True}
            if alice.sent and bob.sent:
                both_dialed.set()
            # Each side only answers once the other has dialed too.
            await both_dialed.wait()
            return {"kind": "ack", "ok": True, "dialed": command["args"]["contact_id"]}

    alice, bob = Dialer(), Dialer()

    await asyncio.wait_for(
        _run(
            _steps(
                {
                    "concurrent": [
                        {
                            "actor": "alice",
                            "send": {
                                "cmd": "start_session",
                                "args": {"contact_id": "${bob.name}"},
                            },
                            "expect_ack": {"ok": True, "dialed": "${bob.name}"},
                        },
                        {
                            "actor": "bob",
                            "send": {"cmd": "start_session", "args": {"contact_id": "alice"}},
                            "expect_ack": {"ok": True},
                        },
                    ]
                },
                # Each actor's reply is captured under its own name.
                {
                    "actor": "alice",
                    "send": {
                        "cmd": "echo",
                        "args": {"mine": "${alice.dialed}", "theirs": "${bob.dialed}"},
                    },
                    "expect_ack": {"ok": True},
                },
            ),
            {"bob.name": "bob"},
            alice=alice,
            bob=bob,
        ),
        5,
    )

    assert alice.sent[1]["args"] == {"mine": "bob", "theirs": "alice"}


async def test_concurrent_step_fails_on_another_ack_a_timeout_or_an_error() -> None:
    def scenario(**bob_step: object) -> dict:
        return _steps(
            {
                "concurrent": [
                    {"actor": "alice", "send": {"cmd": "start_call"}, "expect_ack": {"ok": True}},
                    {
                        "actor": "bob",
                        "send": {"cmd": "start_call"},
                        "expect_ack": {"ok": True},
                        **bob_step,
                    },
                ]
            }
        )

    refused = _ScriptedActor(replies={"start_call": {"ok": False, "error": "busy"}})
    with pytest.raises(
        AssertionError, match="concurrent send expectation failed for actor 'bob'"
    ):
        await _run(scenario(), alice=_ScriptedActor(), bob=refused)

    silent = _ScriptedActor(never_answers=("start_call",))
    with pytest.raises(AssertionError, match="concurrent send command timed out"):
        await _run(scenario(send_timeout=0.1), alice=_ScriptedActor(), bob=silent)

    class Exited(_ScriptedActor):
        async def send(self, command: dict) -> dict:
            raise RuntimeError("CLI stdout closed (exit code 101)")

    with pytest.raises(
        AssertionError, match=r"concurrent send command failed: CLI stdout closed"
    ):
        await _run(scenario(), alice=_ScriptedActor(), bob=Exited())


async def test_restart_actor_restores_the_identity_it_had() -> None:
    alice = _ScriptedActor()
    alice.identity_peer_id = "5a1f11ff"

    await _run(
        _steps(
            {"restart_actor": "alice"},
            {
                "actor": "alice",
                "send": {"cmd": "echo", "args": {"peer": "${alice.peer_id}"}},
                "expect_ack": {"ok": True},
            },
        ),
        {"alice.identity_key_b64": "c2VjcmV0", "alice.peer_id": "stale"},
        alice=alice,
    )

    assert alice.restarts == 1
    assert alice.sent[0] == {"cmd": "set_identity", "args": {"key_b64": "c2VjcmV0"}}
    assert alice.identity_peer_id == "5a1f11ff"
    assert alice.sent[1]["args"] == {"peer": "5a1f11ff"}


async def test_restart_actor_fails_without_a_key_or_when_the_identity_is_refused() -> None:
    with pytest.raises(
        AssertionError, match="missing scenario variable 'alice.identity_key_b64'"
    ):
        await _run(_steps({"restart_actor": "alice"}), alice=_ScriptedActor())

    refused = _ScriptedActor(replies={"set_identity": {"ok": False, "error": "bad key"}})
    with pytest.raises(AssertionError, match="alice restart set_identity mismatch"):
        await _run(
            _steps({"restart_actor": "alice"}),
            {"alice.identity_key_b64": "c2VjcmV0"},
            alice=refused,
        )


async def test_expect_absent_after_a_restart_reads_the_new_output() -> None:
    class Restarted(_ScriptedActor):
        async def restart(self) -> None:
            await super().restart()
            # A restarted CLI starts a new record. This one ends a call a moment later.
            self._transcript.clear()
            ended = {"type": "call_state", "call_id": 3, "state": {"CallEnded": ["", False]}}
            asyncio.get_running_loop().call_later(0.02, self.emit, ended)

    alice = Restarted(events={"start_call": [{"type": "statistics", "loss": 0}] * 3})

    with pytest.raises(AssertionError, match="unexpected event for actor 'alice'"):
        await _run(
            _steps(
                {"actor": "alice", "send": {"cmd": "start_call"}, "expect_ack": {"ok": True}},
                # The runner has now seen more lines than the new record will have.
                {"actor": "alice", "send": {"cmd": "set_muted"}, "expect_ack": {"ok": True}},
                {"restart_actor": "alice"},
                {
                    "actor": "alice",
                    "expect_absent": {
                        "type": "call_state",
                        "timeout": 0.2,
                        "match": {"state": "CallEnded"},
                    },
                },
            ),
            {"alice.identity_key_b64": "c2VjcmV0"},
            alice=alice,
        )


async def test_sleep_step_waits_before_the_next_step() -> None:
    alice = _ScriptedActor()
    started = asyncio.get_running_loop().time()

    await _run(
        _steps(
            {"sleep": 0.2},
            {"actor": "alice", "send": {"cmd": "end_call"}, "expect_ack": {"ok": True}},
        ),
        alice=alice,
    )

    assert asyncio.get_running_loop().time() - started >= 0.2
    assert [command["cmd"] for command in alice.sent] == ["end_call"]


@pytest.mark.parametrize(
    "step",
    [
        {"actor": "mallory", "send": {"cmd": "end_call"}, "expect_ack": {"ok": True}},
        {
            "concurrent": [
                {"actor": "mallory", "send": {"cmd": "end_call"}, "expect_ack": {"ok": True}}
            ]
        },
        {"restart_actor": "mallory"},
    ],
    ids=["step", "concurrent", "restart"],
)
async def test_unknown_actor_fails(step: dict) -> None:
    alice = _ScriptedActor()

    with pytest.raises(AssertionError, match="unknown actor 'mallory'"):
        await _run(_steps(step), alice=alice)
    assert alice.sent == []


_END_CALL = {"cmd": "end_call"}
_ACKED = {"ok": True}
# Each scenario has a part that the runner would skip, with the problem it must name.
_MALFORMED_SCENARIOS = {
    "not a mapping": (["steps"], "it is not a mapping"),
    "no steps": ({"name": "no steps"}, "it has no steps"),
    "empty steps": ({"name": "empty", "steps": []}, "it has no steps"),
    "steps that are no list": ({"steps": {"actor": "alice"}}, "it has no steps"),
    "misspelled steps": (
        {"stpes": [{"actor": "alice", "send": _END_CALL, "expect_ack": _ACKED}]},
        "unknown key 'stpes'; it has no steps",
    ),
    "step that is not a mapping": (_steps("alice sends end_call"), "step 1 is not a mapping"),
    "misspelled expect_event": (
        _steps({"actor": "alice", "expect_evnt": {"type": "call_state", "timeout": 1.0}}),
        "step 1 has unknown keys ['expect_evnt']",
    ),
    "misspelled expect_ack": (
        _steps({"actor": "alice", "send": _END_CALL, "expect_akc": {"ok": False}}),
        "step 1 has unknown keys ['expect_akc']",
    ),
    "step without an actor": (
        _steps({"send": _END_CALL, "expect_ack": _ACKED}),
        "step 1 names no actor",
    ),
    "step without an action": (_steps({"actor": "alice"}), "step 1 does nothing"),
    "expect_ack without send": (
        _steps({"actor": "alice", "expect_ack": _ACKED, "expect_event": {"type": "ready"}}),
        "step 1 expects an ack without a send",
    ),
    "send_timeout without send": (
        _steps({"actor": "alice", "send_timeout": 5.0, "expect_event": {"type": "ready"}}),
        "step 1 expects an ack without a send",
    ),
    "send without expect_ack": (
        _steps({"actor": "alice", "send": _END_CALL}),
        "step 1 sends without an expect_ack",
    ),
    "event that is not a mapping": (
        _steps({"actor": "alice", "expect_event": "ready"}),
        "step 1 has an expect_event that is not a mapping",
    ),
    "misspelled event field": (
        _steps({"actor": "alice", "expect_event": {"type": "ready", "timeuot": 1.0}}),
        "step 1 has unknown expect_event keys ['timeuot']",
    ),
    "misspelled absent field": (
        _steps({"actor": "alice", "expect_absent": {"tpye": "ready", "timeout": 0}}),
        "step 1 has unknown expect_absent keys ['tpye']",
    ),
    "concurrent without steps": (_steps({"concurrent": []}), "step 1 lists no concurrent steps"),
    "concurrent step that is not a mapping": (
        _steps({"concurrent": ["alice"]}),
        "step 1 has a concurrent step that is not a mapping",
    ),
    "concurrent without send": (
        _steps({"concurrent": [{"actor": "alice", "expect_ack": _ACKED}]}),
        "step 1 has a concurrent step without ['send']",
    ),
    "concurrent without expect_ack": (
        _steps({"concurrent": [{"actor": "alice", "send": _END_CALL}]}),
        "step 1 has a concurrent step without ['expect_ack']",
    ),
    "concurrent with an event": (
        _steps(
            {
                "concurrent": [
                    {"actor": "alice", "send": _END_CALL, "expect_ack": _ACKED, "expect_event": {}}
                ]
            }
        ),
        "step 1 has unknown concurrent keys ['expect_event']",
    ),
    "sleep with a send": (
        _steps({"sleep": 0, "actor": "alice", "send": _END_CALL, "expect_ack": _ACKED}),
        "step 1 has keys beside 'sleep'",
    ),
    "restart with a send": (
        _steps({"restart_actor": "alice", "send": _END_CALL}),
        "step 1 has keys beside 'restart_actor'",
    ),
    "two problems after a good step": (
        _steps(
            {"actor": "alice", "send": _END_CALL, "expect_ack": _ACKED},
            {"actor": "alice"},
            {"actor": "alice", "send": _END_CALL},
        ),
        "scenario is malformed: step 2 does nothing; step 3 sends without an expect_ack",
    ),
}


@pytest.mark.parametrize(
    ("scenario", "problem"), _MALFORMED_SCENARIOS.values(), ids=list(_MALFORMED_SCENARIOS)
)
async def test_scenario_with_a_part_the_runner_would_skip_fails(
    scenario: object, problem: str
) -> None:
    alice = _ScriptedActor()
    alice.emit({"type": "ready", "version": "0.1.0"})

    with pytest.raises(AssertionError, match="scenario is malformed: ") as refused:
        await _run(scenario, alice=alice)

    assert problem in str(refused.value)
    assert alice.sent == [], "nothing runs before the whole scenario is checked"


async def test_scenario_may_carry_a_name_and_extension_keys() -> None:
    alice = _ScriptedActor()

    await _run(
        {
            "name": "anchors",
            "x-shared-ack": {"ok": True},
            "steps": [{"actor": "alice", "send": _END_CALL, "expect_ack": {"ok": True}}],
        },
        alice=alice,
    )

    assert alice.sent == [_END_CALL]


async def test_expect_absent_step_covers_everything_since_the_last_awaited_event() -> None:
    # The call ends in the same read as it connects, before the absence step starts.
    alice = _ScriptedActor(
        events={
            "start_call": [
                {"type": "call_state", "call_id": 3, "state": "Connected"},
                {"type": "call_state", "call_id": 3, "state": {"CallEnded": ["reset", True]}},
            ]
        }
    )
    bob = _ScriptedActor()

    with pytest.raises(AssertionError, match="unexpected event for actor 'alice'"):
        await _run(
            _steps(
                {
                    "actor": "alice",
                    "send": {"cmd": "start_call"},
                    "expect_ack": {"ok": True},
                    "expect_event": {
                        "type": "call_state",
                        "timeout": 1.0,
                        "match": {"state": "Connected"},
                    },
                },
                {"actor": "bob", "send": {"cmd": "set_muted"}, "expect_ack": {"ok": True}},
                {
                    "actor": "alice",
                    "expect_absent": {
                        "type": "call_state",
                        "timeout": 0,
                        "match": {"state": "CallEnded"},
                    },
                },
            ),
            alice=alice,
            bob=bob,
        )


async def test_expect_absent_step_ignores_what_came_before_the_actors_last_command() -> None:
    alice = _ScriptedActor()
    alice.emit({"type": "call_state", "call_id": 2, "state": {"CallEnded": ["", False]}})

    await _run(
        _steps(
            {"actor": "alice", "send": {"cmd": "start_call"}, "expect_ack": {"ok": True}},
            {
                "actor": "alice",
                "expect_absent": {
                    "type": "call_state",
                    "timeout": 0,
                    "match": {"state": "CallEnded"},
                },
            },
        ),
        alice=alice,
    )

