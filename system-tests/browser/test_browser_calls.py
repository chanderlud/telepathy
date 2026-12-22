"""Calls between the web build in Chromium and other peers, over the test relay.

Each test drives the app the way a user would: it copies its peer ID from
settings, adds the other side as a contact, places or answers a call, chats,
and hangs up. The native peer is telepathy-cli.
"""

from __future__ import annotations

from peers import Discovery, NativePeer
from web_app import WebApp


def _call_state(state: object):
    return lambda event: event.get("type") == "call_state" and event.get("state") == state


def _call_ended(event: dict) -> bool:
    state = event.get("state")
    return event.get("type") == "call_state" and isinstance(state, dict) and "CallEnded" in state


def _hears_audio(event: dict) -> bool:
    """The CLI decoded and played non-silent audio from its peer."""
    return event.get("type") == "statistics" and event.get("output_level", 0) > 0


def _chat(text: str):
    return lambda event: event.get("type") == "message_received" and event.get("text") == text


async def _pair_with_cli(app: WebApp, cli: NativePeer, discovery: Discovery) -> str:
    """Makes the browser and the CLI contacts of each other and waits for their session."""
    browser_peer_id = await app.own_peer_id()
    await cli.command(
        "add_contact", id="browser", nickname="Ingrid Sørensen", peer_id=browser_peer_id
    )
    await discovery.wait_for_pkarr_record(browser_peer_id)
    await app.add_contact("Tomás Ortega", cli.peer_id)
    await app.wait_until_online()
    return browser_peer_id


async def test_browser_calls_native_cli(open_app, start_cli, discovery) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)

    await app.call()
    prompt = await cli.event(lambda e: e.get("type") == "accept_call_prompt")
    assert prompt["contact_id"] == "browser"
    await cli.command("accept_call", request_id=prompt["request_id"], accept=True)
    await cli.event(_call_state("Connected"))
    await app.wait_for_active_call()

    # The browser's fake microphone reaches the CLI as decoded audio.
    await cli.event(_hears_audio, timeout=30)

    greeting = "Hej Tomás! Hører du mig? 🎧"
    await app.send_chat(greeting)
    await cli.event(_chat(greeting))

    reply = "¡Sí, perfectamente! — 1·2·3"
    await cli.command("send_chat", contact_id="browser", text=reply, attachments=[])
    await app.expect_chat(reply)

    await app.end_call()
    await cli.event(_call_ended)
    await app.wait_for_call_ended()


async def test_native_cli_calls_browser(open_app, start_cli, discovery) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)

    await cli.command("start_call", contact_id="browser")
    # Answering opens the browser's microphone for the incoming call.
    await app.accept_call_from("Tomás Ortega")
    await cli.event(_call_state("Connected"))
    await app.wait_for_active_call()
    await cli.event(_hears_audio, timeout=30)

    note = "Llamada entrante desde la CLI ✓"
    await cli.command("send_chat", contact_id="browser", text=note, attachments=[])
    await app.expect_chat(note)

    await cli.command("end_call")
    await app.wait_for_call_ended()


async def test_a_call_whose_prompt_fails_to_open_is_declined(
    open_app, start_cli, discovery
) -> None:
    """The prompt loads its sound first. An exception there used to end the core."""
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)
    await app.fail_sound("incoming")

    await cli.command("start_call", contact_id="browser")

    ended = await cli.event(_call_ended)
    assert "did not accept" in ended["state"]["CallEnded"][0]
    # The core still runs, so the user can call back.
    await app.call()
    prompt = await cli.event(lambda e: e.get("type") == "accept_call_prompt")
    await cli.command("accept_call", request_id=prompt["request_id"], accept=True)
    await app.wait_for_active_call()


async def test_browser_calls_browser(open_app, discovery) -> None:
    ingrid = await open_app("ingrid-browser")
    kenji = await open_app("kenji-browser")
    ingrid_peer_id = await ingrid.own_peer_id()
    kenji_peer_id = await kenji.own_peer_id()
    assert ingrid_peer_id != kenji_peer_id

    await ingrid.add_contact("Kenji Watanabe", kenji_peer_id)
    await discovery.wait_for_pkarr_record(ingrid_peer_id)
    await kenji.add_contact("Ingrid Sørensen", ingrid_peer_id)
    await ingrid.wait_until_online()
    await kenji.wait_until_online()

    await ingrid.call()
    await kenji.accept_call_from("Ingrid Sørensen")
    await ingrid.wait_for_active_call()
    await kenji.wait_for_active_call()

    question = "Kenji, can you hear the beep? 🔔"
    await ingrid.send_chat(question)
    await kenji.expect_chat(question)
    answer = "はい、聞こえます"
    await kenji.send_chat(answer)
    await ingrid.expect_chat(answer)

    await kenji.end_call()
    await ingrid.wait_for_call_ended()
    await kenji.wait_for_call_ended()


async def test_failed_audio_worklet_releases_the_microphone(
    open_app, start_cli, discovery
) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)
    await app.watch_microphone()
    await app.fail_audio_worklet()

    await app.call()

    await app.expect_microphone_tracks("ended")
    await app.expect_microphone_contexts("closed")
