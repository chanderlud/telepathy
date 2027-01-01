"""Drives the Telepathy web build in Chromium through Flutter's semantics tree."""

from __future__ import annotations

import asyncio
import json
import re
from collections.abc import Awaitable, Callable
from pathlib import Path

from playwright.async_api import BrowserContext, Download, Page, expect

APP_START_TIMEOUT_MS = 90_000
NETWORK_TIMEOUT_MS = 60_000
UI_TIMEOUT_MS = 15_000

# Chromium refuses every permission a context was not granted.
OTHER_PERMISSIONS = ["clipboard-read", "clipboard-write"]
ALL_PERMISSIONS = ["microphone", *OTHER_PERMISSIONS]

# Runs before any of the page's own code, so it sees every microphone request.
WATCH_MICROPHONE = """(() => {
  const watch = { requests: 0, tracks: [], contexts: [], ready: Promise.resolve() };
  const devices = navigator.mediaDevices;
  const open = devices.getUserMedia.bind(devices);
  devices.getUserMedia = async (constraints) => {
    watch.requests += 1;
    const ready = watch.ready;
    watch.ready = Promise.resolve();
    const stream = await open(constraints);
    watch.tracks.push(...stream.getTracks());
    await ready;
    return stream;
  };
  const createSource = AudioContext.prototype.createMediaStreamSource;
  AudioContext.prototype.createMediaStreamSource = function (stream) {
    watch.contexts.push(this);
    return createSource.call(this, stream);
  };
  window.microphoneWatch = watch;
})();"""


def network_settings(relay_url: str, pkarr_relay: str) -> dict[str, object]:
    """SharedPreferences values that point the app at the test relay and PKARR server.

    Marking the legacy migration done stops it from copying prefixed keys over these.
    """
    return {
        "prefs_migrated_to_async_v1": True,
        "customRelaysEnabled": True,
        "relays": [relay_url],
        "customPkarrEnabled": True,
        "pkarrRelay": pkarr_relay,
    }


class WebApp:
    """One browser profile running the app, driven through its accessible UI."""

    def __init__(self, name: str, context: BrowserContext, page: Page) -> None:
        self.name = name
        self.context = context
        self.page = page
        self.console: list[str] = []
        self.page_errors: list[str] = []
        page.on("console", lambda message: self.console.append(f"[{message.type}] {message.text}"))
        page.on("pageerror", self._record_page_error)

    def _record_page_error(self, error: Exception) -> None:
        stack = getattr(error, "stack", None) or str(error)
        self.page_errors.append(stack)
        self.console.append(f"[pageerror] {stack}")

    @classmethod
    async def launch(
        cls,
        name: str,
        context: BrowserContext,
        url: str,
        settings: dict[str, object],
        *,
        first_launch: bool,
    ) -> "WebApp":
        # Seed settings only on the first load of this profile.
        await context.add_init_script(
            "Error.stackTraceLimit = 100;"
            f"for (const [key, value] of Object.entries({json.dumps(settings)})) {{"
            "  if (localStorage.getItem(key) === null) localStorage.setItem(key, JSON.stringify(value));"
            "}"
        )
        await context.add_init_script(WATCH_MICROPHONE)
        page = await context.new_page()
        app = cls(name, context, page)
        await page.goto(url)
        await app.enable_semantics()
        if first_launch:
            await page.get_by_role("button", name="Agree and continue").click(
                timeout=APP_START_TIMEOUT_MS
            )
        await app.wait_for_manager_active()
        return app

    async def enable_semantics(self) -> None:
        # Flutter builds its accessibility tree only once a user asks for it.
        placeholder = self.page.locator("flt-semantics-placeholder")
        await placeholder.wait_for(state="attached", timeout=APP_START_TIMEOUT_MS)
        await placeholder.evaluate("element => element.click()")

    async def wait_for_manager_active(self) -> None:
        await expect(self.page.get_by_role("img", name="Manager active icon")).to_be_visible(
            timeout=APP_START_TIMEOUT_MS
        )

    async def own_peer_id(self) -> str:
        """Copies the newest profile's peer ID from settings, as a user would."""
        page = self.page
        await page.get_by_role("button", name="Settings").click()
        await page.get_by_role("button", name="Profiles").click()
        await page.get_by_role("button", name="Copy Peer ID").last.click()
        peer_id = ""
        for _ in range(50):
            peer_id = (await page.evaluate("navigator.clipboard.readText()")).strip()
            if peer_id:
                break
            await page.wait_for_timeout(100)
        await page.get_by_role("button", name="Close Settings").click()
        if not re.fullmatch(r"[0-9a-f]{64}", peer_id):
            raise AssertionError(f"{self.name}: unexpected peer ID on the clipboard: {peer_id!r}")
        return peer_id

    async def switch_to_new_profile(self, name: str) -> None:
        page = self.page
        await page.get_by_role("button", name="Settings").click()
        await page.get_by_role("button", name="Profiles").click()
        await page.get_by_role("button", name="Create Profile").click()
        await self._type_into(page.get_by_role("textbox", name="Name"), name)
        await page.get_by_role("button", name="Create", exact=True).click()
        await page.get_by_role("button", name="Set Active").click()
        # The new profile is listed last, so its button turns once it is active.
        await expect(
            page.get_by_role("button", name=re.compile("^(Set )?Active$")).last
        ).to_have_accessible_name("Active", timeout=NETWORK_TIMEOUT_MS)
        await page.get_by_role("button", name="Close Settings").click()
        await self.wait_for_manager_active()

    async def add_contact(self, nickname: str, peer_id: str) -> None:
        page = self.page
        await page.get_by_role("button", name="Add contact or room").click()
        await page.get_by_role("button", name=re.compile(r"^Contact")).click()
        await self._type_into(page.get_by_role("textbox", name="Nickname"), nickname)
        await self._type_into(page.get_by_role("textbox", name="Peer ID"), peer_id)
        await page.get_by_role("button", name="Add Contact").click()
        # The contact row's label starts with the nickname, then its status.
        row = page.get_by_role("button", name=re.compile(f"^{re.escape(nickname)}"))
        await expect(row).to_be_visible(timeout=UI_TIMEOUT_MS)

    async def wait_for_short_sounds(self) -> None:
        """The app loads these when it starts. Names of assets are not in the page otherwise."""
        await self.page.wait_for_function(
            "() => ['mute', 'unmute', 'deafen', 'undeafen', 'connected', 'call_ended'].every("
            "sound => performance.getEntriesByType('resource')"
            ".some(entry => entry.name.endsWith(`/sounds/${sound}.sea`) && entry.responseEnd))",
            timeout=UI_TIMEOUT_MS,
        )

    async def expect_sound(self, act: Callable[[], Awaitable[None]]) -> None:
        """Waits until the app has played something that is not silence after `act`."""
        await self.page.evaluate(
            "() => { const start = AudioBufferSourceNode.prototype.start;"
            " window.heard = new Promise(resolve => {"
            "  AudioBufferSourceNode.prototype.start = function (...when) {"
            "   if (this.buffer.getChannelData(0).some(sample => Math.abs(sample) > 0.01)) resolve();"
            "   return start.apply(this, when); }; }); }"
        )
        await act()
        await asyncio.wait_for(self.page.evaluate("() => heard"), UI_TIMEOUT_MS / 1_000)

    async def close_tab(self) -> None:
        """Closes the tab as a user does, so the page runs what it has for that."""
        await self.page.close(run_before_unload=True)

    async def fail_sound(self, name: str) -> None:
        """Fails every later attempt to load one of the app's sounds."""
        await self.page.route(f"**/sounds/{name}.sea", lambda route: route.abort())

    async def add_room(self, name: str, member_peer_id: str) -> None:
        page = self.page
        await page.get_by_role("button", name="Add contact or room").click()
        await page.get_by_role("button", name=re.compile(r"^Room")).click()
        await self._type_into(page.get_by_role("textbox", name="Room name"), name)
        await self._type_into(page.get_by_role("textbox", name="Peer ID"), member_peer_id)
        await page.get_by_role("button", name="Add peer ID").click()
        await page.get_by_role("button", name="Create Room").click()
        await expect(self.call_button()).to_be_visible(timeout=UI_TIMEOUT_MS)

    async def leave_room(self) -> None:
        await self.page.get_by_role("button", name="Leave room").click()

    async def start_audio_test(self) -> None:
        page = self.page
        await page.get_by_role("button", name="Settings").click()
        await page.get_by_role("button", name="Audio & Video").click()
        await page.get_by_role("button", name="Sound Test").click()

    async def start_audio_test_again(self) -> None:
        """Starts a test after another one. The app ignores the button for a moment then."""
        page = self.page
        await self._press_until_shown(
            page.get_by_role("button", name="Sound Test"),
            page.get_by_role("button", name="End Test"),
        )

    async def end_audio_test(self) -> None:
        await self.page.get_by_role("button", name="End Test").click()

    async def _type_into(self, field, text: str) -> None:
        """Types the text, because setting the DOM value does not reach Flutter.

        Flutter overwrites keystrokes that land before it attaches its editing state.
        Nothing in the DOM marks that moment, so retype until the text is there.
        """
        # Flutter drops text typed into a tab behind another one.
        await self.page.bring_to_front()
        await field.click()
        await expect(field).to_be_focused(timeout=UI_TIMEOUT_MS)
        for _ in range(3):
            await self.page.keyboard.type(text)
            if await field.input_value() == text:
                break
            await self.page.keyboard.press("ControlOrMeta+A")
        await expect(field).to_have_value(text, timeout=UI_TIMEOUT_MS)

    async def wait_until_online(self) -> None:
        """Waits for the only contact's session to connect, which shows its call button."""
        await expect(self.call_button()).to_be_visible(timeout=NETWORK_TIMEOUT_MS)

    def call_button(self):
        return self.page.get_by_role("button", name="Call icon")

    def end_call_button(self):
        return self.page.get_by_role("button", name="End call icon")

    def chat_box(self):
        return self.page.get_by_role("textbox", name=re.compile(r"^(Chat|Message)"))

    async def call(self) -> None:
        await self.call_button().click()

    async def call_again(self) -> None:
        """Calls after another call ended. The app ignores the button for a moment then."""
        await self._press_until_shown(self.call_button(), self.end_call_button())

    async def _press_until_shown(self, button, result) -> None:
        for _ in range(UI_TIMEOUT_MS // 1_000):
            await button.click()
            try:
                await expect(result).to_be_visible(timeout=1_000)
                return
            except AssertionError:
                continue
        raise AssertionError(f"{self.name}: pressing {button} never showed {result}")

    async def wait_for_call_from(self, nickname: str) -> None:
        await expect(self.page.get_by_text(f"Accept call from {nickname}?")).to_be_visible(
            timeout=NETWORK_TIMEOUT_MS
        )

    async def accept_call_from(self, nickname: str) -> None:
        await self.wait_for_call_from(nickname)
        await self.page.get_by_role("button", name="Accept").click()

    async def decline_call_from(self, nickname: str) -> None:
        await self.wait_for_call_from(nickname)
        await self.page.get_by_role("button", name="Deny").click()

    async def wait_for_active_call(self) -> None:
        """Chat is enabled only while a call is connected."""
        await expect(self.end_call_button()).to_be_visible(timeout=NETWORK_TIMEOUT_MS)
        await expect(self.chat_box()).to_be_enabled(timeout=NETWORK_TIMEOUT_MS)

    async def send_chat(self, text: str) -> None:
        await self._type_into(self.chat_box(), text)
        await self.page.get_by_role("button", name="Send message").click()

    async def attach_file(self, path: Path) -> None:
        async with self.page.expect_file_chooser() as chooser:
            await self.page.get_by_role("button", name="Attach file").click()
        await (await chooser.value).set_files(path)
        remove = self.page.get_by_role("button", name=f"Remove attachment {path.name}")
        await expect(remove).to_be_visible(timeout=UI_TIMEOUT_MS)

    async def save_file(self, stem: str) -> Download:
        """Accepts the received file whose name starts with `stem`."""
        save = self.page.get_by_role("button", name=re.compile(f"^Save {re.escape(stem)}"))
        await expect(save).to_be_visible(timeout=NETWORK_TIMEOUT_MS)
        async with self.page.expect_download() as download:
            await save.click()
        return await download.value

    async def expect_chat(self, text: str) -> None:
        await expect(self.page.get_by_text(text)).to_be_visible(timeout=NETWORK_TIMEOUT_MS)

    async def end_call(self) -> None:
        await self.end_call_button().click()

    async def wait_for_call_ended(self) -> None:
        await expect(self.end_call_button()).to_have_count(0, timeout=NETWORK_TIMEOUT_MS)
        await expect(self.call_button()).to_be_visible(timeout=NETWORK_TIMEOUT_MS)
        await expect(self.chat_box()).to_be_disabled(timeout=UI_TIMEOUT_MS)

    async def refuse_microphone(self) -> None:
        """Makes the browser refuse the microphone, as when the user blocks it."""
        await self.context.clear_permissions()
        await self.context.grant_permissions(OTHER_PERMISSIONS)

    async def allow_microphone(self) -> None:
        await self.context.grant_permissions(ALL_PERMISSIONS)

    async def close_dialog(self, title: str, message: str) -> None:
        """Waits for the dialog with this title and message, and closes it."""
        page = self.page
        await expect(page.get_by_text(title, exact=True)).to_be_visible(timeout=UI_TIMEOUT_MS)
        await expect(page.get_by_text(message)).to_be_visible()
        await page.get_by_role("button", name="Close", exact=True).click()

    async def expect_microphone_requests(self, count: int) -> None:
        await self._expect_watched("requests", count)

    async def hold_microphone(self) -> None:
        """Keeps the app waiting for the next microphone it opens, but not for later ones."""
        await self.page.evaluate(
            "() => { microphoneWatch.ready ="
            " new Promise(resolve => { microphoneWatch.release = resolve; }); }"
        )

    async def release_microphone(self) -> None:
        await self.page.evaluate("() => microphoneWatch.release()")

    async def fail_audio_worklet(self) -> None:
        await self.page.evaluate(
            "() => { AudioWorklet.prototype.addModule ="
            " () => Promise.reject(new DOMException('blocked by the test', 'AbortError')); }"
        )

    async def watch_object_urls(self) -> None:
        """Records the object URLs that the page creates and has not revoked."""
        await self.page.evaluate(
            "() => { window.openObjectUrls = new Set();"
            " const create = URL.createObjectURL; const revoke = URL.revokeObjectURL;"
            " URL.createObjectURL = blob => {"
            " const url = create(blob); openObjectUrls.add(url); return url; };"
            " URL.revokeObjectURL = url => { openObjectUrls.delete(url); revoke(url); }; }"
        )

    async def open_object_urls(self) -> int:
        return await self.page.evaluate("() => openObjectUrls.size")

    async def expect_microphone_tracks(self, *states: str) -> None:
        """Waits until the tracks of every microphone opened so far, oldest first, are in
        these states."""
        await self._expect_watched("tracks.map(track => track.readyState)", list(states))

    async def expect_microphone_contexts(self, *states: str) -> None:
        await self._expect_watched("contexts.map(context => context.state)", list(states))

    async def _expect_watched(self, expression: str, expected: list[str] | int) -> None:
        actual = None
        for _ in range(UI_TIMEOUT_MS // 100):
            actual = await self.page.evaluate(f"() => microphoneWatch.{expression}")
            if actual == expected:
                return
            await self.page.wait_for_timeout(100)
        raise AssertionError(f"{self.name}: {expression} is {actual}, expected {expected}")
