"""Calls between the web build in Chromium and other peers, over the test relay."""

from __future__ import annotations

import asyncio
import re
from pathlib import Path

import pytest
from playwright.async_api import expect

from peers import Discovery, NativePeer, new_identity
from web_app import WebApp

MICROPHONE_REFUSED = "Telepathy needs the microphone"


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
    """The prompt loads its sound first. An exception there must not end the core."""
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
    await _connect_call(ingrid, kenji, discovery)

    question = "Kenji, can you hear the beep? 🔔"
    await ingrid.send_chat(question)
    await kenji.expect_chat(question)
    answer = "はい、聞こえます"
    await kenji.send_chat(answer)
    await ingrid.expect_chat(answer)

    await kenji.end_call()
    await ingrid.wait_for_call_ended()
    await kenji.wait_for_call_ended()


async def _connect_call(ingrid: WebApp, kenji: WebApp, discovery: Discovery) -> None:
    ingrid_peer_id = await ingrid.own_peer_id()
    kenji_peer_id = await kenji.own_peer_id()
    assert ingrid_peer_id != kenji_peer_id

    await discovery.wait_for_pkarr_record(ingrid_peer_id)
    await discovery.wait_for_pkarr_record(kenji_peer_id)
    # Adding a contact starts a dial. Kenji must already admit Ingrid when
    # her first dial reaches him.
    await kenji.add_contact("Ingrid Sørensen", ingrid_peer_id)
    await ingrid.add_contact("Kenji Watanabe", kenji_peer_id)
    await ingrid.wait_until_online()
    await kenji.wait_until_online()

    await ingrid.call()
    await kenji.accept_call_from("Ingrid Sørensen")
    await ingrid.wait_for_active_call()
    await kenji.wait_for_active_call()


async def test_two_tabs_of_one_browser_call_each_other(open_app, discovery) -> None:
    first = await open_app("first-tab")
    second = await open_app("second-tab", beside=first)
    await second.switch_to_new_profile("Second tab")
    await _connect_call(first, second, discovery)

    await first.send_chat("Can you read this in the other tab?")
    await second.expect_chat("Can you read this in the other tab?")
    await second.end_call()
    await first.wait_for_call_ended()


async def test_closing_the_tab_hangs_up(open_app, discovery) -> None:
    first = await open_app("first-tab")
    second = await open_app("second-tab", beside=first)
    await second.switch_to_new_profile("Second tab")
    await _connect_call(first, second, discovery)

    await second.close_tab()

    # A connection that nobody closed times out after half a minute.
    await expect(first.end_call_button()).to_have_count(0, timeout=10_000)
    await expect(first.page.get_by_text("The call ended unexpectedly")).to_have_count(0)


async def test_closing_the_tab_withdraws_a_call_that_still_rings(
    open_app, start_cli, discovery
) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)
    await app.call()
    await cli.event(lambda e: e.get("type") == "accept_call_prompt")

    await app.close_tab()

    # An offer that nobody withdrew rings for ten seconds.
    await cli.event(lambda e: e.get("type") == "accept_call_canceled", timeout=5)


@pytest.mark.parametrize("dialer", ["browser", "cli"])
async def test_closing_the_tab_leaves_a_room(open_app, start_cli, discovery, dialer) -> None:
    app = await open_app("ingrid-browser")
    browser_peer_id = await app.own_peer_id()
    if dialer == "browser":
        cli = await start_cli("tomas-cli", sorts_after=browser_peer_id)
    else:
        cli = await start_cli("tomas-cli", sorts_before=browser_peer_id)
    await discovery.wait_for_pkarr_record(browser_peer_id)
    await app.add_room("Søndagsklubben", cli.peer_id)
    await app.call()
    await cli.command("join_room", members=[cli.peer_id, browser_peer_id])
    await cli.event(_call_state({"RoomJoin": browser_peer_id}))

    await app.close_tab()

    await cli.event(_call_state({"RoomLeave": browser_peer_id}), timeout=10)


async def test_a_file_is_attached_sent_and_saved(open_app, discovery, tmp_path) -> None:
    budget = tmp_path / "budget-ü.pdf"
    budget.write_bytes(b"%PDF-1.7\n" + bytes(range(256)) * 1024)
    ingrid = await open_app("ingrid-browser")
    kenji = await open_app("kenji-browser")
    await _connect_call(ingrid, kenji, discovery)

    await ingrid.attach_file(budget)
    await ingrid.send_chat("The budget")
    await kenji.expect_chat("The budget")
    saved = await kenji.save_file("budget-ü")
    assert saved.suggested_filename.endswith(".pdf")
    assert Path(await saved.path()).read_bytes() == budget.read_bytes()


async def test_declined_call_releases_the_microphone(open_app, start_cli, discovery) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)

    await app.call()
    prompt = await cli.event(lambda e: e.get("type") == "accept_call_prompt")
    await app.expect_microphone_tracks("live")
    await cli.command("accept_call", request_id=prompt["request_id"], accept=False)

    await app.expect_microphone_tracks("ended")


async def test_hanging_up_while_ringing_releases_the_microphone(
    open_app, start_cli, discovery
) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)

    await app.call()
    await cli.event(lambda e: e.get("type") == "accept_call_prompt")
    await app.expect_microphone_tracks("live")
    await app.end_call()
    await cli.event(lambda e: e.get("type") == "accept_call_canceled")

    await app.expect_microphone_tracks("ended")


async def test_caller_leaving_during_setup_releases_the_microphone(
    open_app, start_cli, discovery
) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)
    await app.hold_microphone()

    await cli.command("start_call", contact_id="browser")
    await app.accept_call_from("Tomás Ortega")
    await app.expect_microphone_tracks("live")
    # The caller's session goes away while the browser still opens its microphone.
    await cli.command("stop_session", contact_id="browser")
    await app.release_microphone()

    await app.expect_microphone_tracks("ended")


async def test_held_incoming_call_releases_the_microphone(open_app, disconnecting_caller) -> None:
    caller, peer_id = disconnecting_caller
    assert caller.stdin is not None
    app = await open_app("ingrid-browser")
    await app.add_contact("Tomás Ortega", peer_id)
    await app.wait_until_online()
    await app.hold_microphone()

    # The offer expires ten seconds after it arrives. Complete the check within
    # ten seconds of sending it, while the browser still offers to end the call.
    async with asyncio.timeout(10):
        caller.stdin.write(b"call\n")
        await caller.stdin.drain()
        await app.accept_call_from("Tomás Ortega")
        await app.expect_microphone_tracks("live")

        # Close QUIC without withdrawing the call, then let getUserMedia return.
        caller.stdin.write(b"disconnect\n")
        await caller.stdin.drain()
        assert await caller.wait() == 0
        async with app.page.expect_event(
            "console",
            predicate=lambda message: "call_answer_failed" in message.text
            and "Transport failed on send" in message.text,
        ):
            await app.release_microphone()

        retry_session = app.page.get_by_role("button", name="Retry the session initiation")
        await expect(retry_session).to_be_visible()
        assert await app.end_call_button().is_visible(), "the accepted call must still be held"
        states = await app.page.evaluate(
            "() => microphoneWatch.tracks.map(track => track.readyState)"
        )
        assert states == ["ended"], f"microphone track states while the call was held: {states}"


async def test_failed_audio_worklet_releases_the_microphone(
    open_app, start_cli, discovery
) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)
    await app.fail_audio_worklet()
    await app.watch_object_urls()

    await app.call()

    await app.expect_microphone_tracks("ended")
    await app.expect_microphone_contexts("closed")
    assert await app.open_object_urls() == 0


async def _pair_with_waiting_winning_dial(app: WebApp, start_cli, discovery) -> NativePeer:
    """Pairs the browser with a CLI whose winning dial is parked. Releasing
    session_connecting lets that dial replace the session that the browser dialed."""
    browser_peer_id = await app.own_peer_id()
    cli = await start_cli("tomas-cli", sorts_before=browser_peer_id)
    await cli.command(
        "add_contact", id="browser", nickname="Ingrid Sørensen", peer_id=browser_peer_id
    )
    await discovery.wait_for_pkarr_record(browser_peer_id)
    await cli.command("stall_callback", kind="session_connecting", contact_id="browser")
    await cli.command("start_session", contact_id="browser")
    await cli.event(lambda e: e.get("type") == "callback_stalled")
    await app.add_contact("Tomás Ortega", cli.peer_id)
    await app.wait_until_online()
    return cli


async def test_call_moved_to_a_replacement_session_sends_audio(
    open_app, start_cli, discovery
) -> None:
    app = await open_app("ingrid-browser")
    cli = await _pair_with_waiting_winning_dial(app, start_cli, discovery)

    await cli.command("start_call", contact_id="browser")
    await app.accept_call_from("Tomás Ortega")
    await app.wait_for_active_call()
    await app.expect_microphone_tracks("live")
    await cli.command("release_callback", kind="session_connecting")

    # The call lost its session and its audio, and the replacement opened the
    # microphone again for the same call.
    await app.expect_microphone_tracks("ended", "live")
    await cli.event(_call_state("Connected"))
    await cli.event(_hears_audio, timeout=30)
    await expect(app.end_call_button()).to_be_visible()

    await app.end_call()
    await cli.event(_call_ended)
    await app.wait_for_call_ended()
    await app.expect_microphone_tracks("ended", "ended")


async def test_microphone_opened_too_late_for_its_call_closes(
    open_app, start_cli, discovery
) -> None:
    app = await open_app("ingrid-browser")
    cli = await _pair_with_waiting_winning_dial(app, start_cli, discovery)
    await app.hold_microphone()

    await cli.command("start_call", contact_id="browser")
    await app.accept_call_from("Tomás Ortega")
    await app.expect_microphone_tracks("live")
    # The session is replaced while the microphone still opens, and the call connects
    # on the replacement with one of its own.
    await cli.command("release_callback", kind="session_connecting")
    await app.expect_microphone_tracks("live", "live")
    await app.wait_for_active_call()
    await app.release_microphone()

    await app.expect_microphone_tracks("ended", "live")
    await cli.event(_call_state("Connected"))
    await cli.event(_hears_audio, timeout=30)


async def test_microphone_opened_too_late_for_a_held_call_closes(
    open_app, start_cli, discovery
) -> None:
    app = await open_app("ingrid-browser")
    cli = await _pair_with_waiting_winning_dial(app, start_cli, discovery)
    browser_peer_id = await app.own_peer_id()
    await app.hold_microphone()

    await cli.command("start_call", contact_id="browser")
    await app.accept_call_from("Tomás Ortega")
    await app.expect_microphone_tracks("live")
    # The replacement session connects the call with a microphone of its own.
    await cli.command("release_callback", kind="session_connecting")
    await app.wait_for_active_call()
    await app.expect_microphone_tracks("live", "live")
    # The caller crashes and connects again without calling. The app keeps showing the
    # call for a while, in case the caller repeats its offer.
    await cli.process.crash()
    restarted = await start_cli("tomas-cli-restarted", same_identity_as=cli)
    await restarted.command(
        "add_contact", id="browser", nickname="Ingrid Sørensen", peer_id=browser_peer_id
    )
    await restarted.command("start_session", contact_id="browser")
    await app.expect_microphone_tracks("live", "ended")
    await expect(app.end_call_button()).to_be_visible()

    await app.release_microphone()

    await app.expect_microphone_tracks("ended", "ended")
    await expect(app.end_call_button()).to_be_visible()


async def test_opening_the_app_leaves_the_microphone_closed(open_app) -> None:
    app = await open_app("ingrid-browser")

    # The browser asks its user whenever the page requests the microphone.
    await app.expect_microphone_requests(0)


async def test_fonts_the_app_does_not_bundle_come_from_its_own_server(open_app, web_url) -> None:
    app = await open_app("ingrid-browser")
    fonts: list[str] = []
    app.page.on(
        "request",
        lambda request: fonts.append(request.url) if request.url.endswith(".woff2") else None,
    )

    _, peer_id = new_identity()
    async with (
        app.page.expect_response(re.compile("/notosansarabic/")) as arabic,
        app.page.expect_response(re.compile("/notocoloremoji/")) as emoji,
    ):
        await app.add_contact("أميرة 😀", peer_id)

    assert (await arabic.value).ok
    assert (await emoji.value).ok
    assert [url for url in fonts if not url.startswith(web_url)] == []


async def test_declining_a_call_never_requests_the_microphone(
    open_app, start_cli, discovery
) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)

    await cli.command("start_call", contact_id="browser")
    await app.wait_for_call_from("Tomás Ortega")
    await app.expect_microphone_requests(0)
    await app.decline_call_from("Tomás Ortega")

    await cli.event(_call_ended)
    await app.expect_microphone_requests(0)


async def test_call_after_refusing_the_microphone(open_app, start_cli, discovery) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)
    await app.refuse_microphone()

    await app.call()
    await app.close_dialog("Call failed", MICROPHONE_REFUSED)
    await app.expect_microphone_requests(1)
    await app.wait_for_call_ended()

    await app.allow_microphone()
    await app.call_again()
    prompt = await cli.event(lambda e: e.get("type") == "accept_call_prompt")
    await cli.command("accept_call", request_id=prompt["request_id"], accept=True)
    await app.wait_for_active_call()
    await cli.event(_hears_audio, timeout=30)
    await app.expect_microphone_requests(2)


async def test_accepting_a_call_but_refusing_the_microphone_ends_it(
    open_app, start_cli, discovery
) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)
    await app.refuse_microphone()

    await cli.command("start_call", contact_id="browser")
    await app.accept_call_from("Tomás Ortega")

    await app.close_dialog("Call failed", MICROPHONE_REFUSED)
    await app.expect_microphone_requests(1)
    await cli.event(_call_ended)
    await app.wait_for_call_ended()


async def test_hanging_up_while_the_browser_asks_for_the_microphone(
    open_app, start_cli, discovery
) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)

    await app.hold_microphone()
    await app.call()
    await app.expect_microphone_tracks("live")
    await app.end_call()
    await app.wait_for_call_ended()
    # Answering the prompt afterwards leaves nothing open.
    await app.release_microphone()
    await app.expect_microphone_tracks("ended")

    await app.hold_microphone()
    await cli.command("start_call", contact_id="browser")
    await app.accept_call_from("Tomás Ortega")
    await app.expect_microphone_tracks("ended", "live")
    await app.end_call()
    await cli.event(_call_ended)
    await app.wait_for_call_ended()

    # The app can call again while the browser still asks for the ended call.
    await app.call_again()
    prompt = await cli.event(lambda e: e.get("type") == "accept_call_prompt")
    await cli.command("accept_call", request_id=prompt["request_id"], accept=True)
    await app.wait_for_active_call()
    await app.release_microphone()
    await app.expect_microphone_tracks("ended", "ended", "live")


async def test_accepted_call_expires_while_the_browser_asks_for_the_microphone(
    open_app, start_cli, discovery
) -> None:
    cli = await start_cli("tomas-cli")
    app = await open_app("ingrid-browser")
    await _pair_with_cli(app, cli, discovery)
    await app.hold_microphone()

    await cli.command("start_call", contact_id="browser")
    await app.accept_call_from("Tomás Ortega")

    await cli.event(_call_ended)
    await app.close_dialog("Call failed", "The connection timed out")
    await app.wait_for_call_ended()
    await app.release_microphone()
    await app.expect_microphone_tracks("ended")


async def test_ending_an_audio_test_while_the_browser_asks_for_the_microphone(open_app) -> None:
    app = await open_app("ingrid-browser")
    await app.hold_microphone()

    await app.start_audio_test()
    await app.expect_microphone_tracks("live")
    await app.end_audio_test()
    await expect(app.page.get_by_role("button", name="Sound Test")).to_be_visible()

    await app.release_microphone()
    await app.expect_microphone_tracks("ended")


async def test_joining_a_room_after_refusing_the_microphone(open_app) -> None:
    app = await open_app("ingrid-browser")
    _, absent_member = new_identity()
    await app.add_room("Søndagsklubben", absent_member)
    await app.refuse_microphone()

    await app.call()
    await app.close_dialog("Call failed", MICROPHONE_REFUSED)
    await app.expect_microphone_requests(1)

    await app.allow_microphone()
    await app.call_again()
    await expect(app.page.get_by_text("Waiting for peers")).to_be_visible()
    await app.expect_microphone_tracks("live")


async def test_audio_test_after_refusing_the_microphone(open_app) -> None:
    app = await open_app("ingrid-browser")
    await app.refuse_microphone()

    await app.start_audio_test()
    await app.close_dialog("Error in Audio Test", MICROPHONE_REFUSED)
    await app.expect_microphone_requests(1)

    await app.allow_microphone()
    await app.start_audio_test_again()
    await app.expect_microphone_tracks("live")


async def test_leaving_a_room_releases_the_microphone(open_app) -> None:
    app = await open_app("ingrid-browser")
    _, absent_member = new_identity()
    await app.add_room("Søndagsklubben", absent_member)

    await app.call()
    await expect(app.page.get_by_text("Waiting for peers")).to_be_visible()
    await app.expect_microphone_tracks("live")
    await app.leave_room()

    await app.expect_microphone_tracks("ended")


async def test_ending_an_audio_test_releases_the_microphone(open_app) -> None:
    app = await open_app("ingrid-browser")

    await app.start_audio_test()
    await app.expect_microphone_tracks("live")
    await app.end_audio_test()

    await app.expect_microphone_tracks("ended")
