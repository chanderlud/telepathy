from __future__ import annotations

import copy

import pytest

from harness.process import _normalize_command_payload


def test_unit_command_drops_empty_args() -> None:
    payload = {"cmd": "start_manager", "args": {}}

    normalized = _normalize_command_payload(payload)

    assert normalized == {"cmd": "start_manager"}


def test_non_unit_command_keeps_default_args_object() -> None:
    payload = {"cmd": "start_session"}

    normalized = _normalize_command_payload(payload)

    assert normalized["cmd"] == "start_session"
    assert normalized["args"] == {}


def test_add_contact_legacy_fields_are_mapped() -> None:
    payload = {
        "cmd": "add_contact",
        "args": {"contact_id": "bob", "peer_id": "peer-123"},
    }
    given = copy.deepcopy(payload)

    normalized = _normalize_command_payload(payload)

    assert payload == given, "the command of the caller was changed"
    assert normalized["cmd"] == "add_contact"
    assert normalized["args"] == {
        "id": "bob",
        "nickname": "bob",
        "peer_id": "peer-123",
    }

def test_add_contact_keeps_the_nickname_it_was_given() -> None:
    command = {"cmd": "add_contact", "args": {"id": "bob", "nickname": "Bjørn", "peer_id": "ff"}}

    assert _normalize_command_payload(command) == command


@pytest.mark.parametrize(
    "command",
    [
        {"cmd": 7},
        {"id": "nameless"},
        {"cmd": "shutdown", "args": {"force": True}},
        {"cmd": "start_session", "args": {"contact_id": "bob"}},
        {"cmd": "send_chat", "args": "not an object"},
        {
            "cmd": "add_contact",
            "args": {"contact_id": "bob", "id": "robert", "nickname": "Bob", "peer_id": "ff"},
        },
    ],
    ids=lambda command: str(command.get("cmd")),
)
def test_command_without_a_rule_reaches_the_cli_as_it_was_written(command: dict) -> None:
    """A test of a malformed command needs it to get to the CLI."""
    assert _normalize_command_payload(command) == command
