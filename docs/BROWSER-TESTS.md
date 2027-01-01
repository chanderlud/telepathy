# Browser End-to-End Tests

`system-tests/browser` runs the Flutter web build in headless Chromium and
drives it the way a user does: it copies the profile's peer ID from settings,
adds the other side as a contact, places or answers a call, chats and hangs
up. Every peer uses the same Compose relay and PKARR server as the system tests
(see [SYSTEM-TESTS.md](SYSTEM-TESTS.md)).

| Test | Peers | Checks |
| --- | --- | --- |
| `test_browser_calls_native_cli` | browser calls `telepathy-cli` | call connects on both sides, the CLI plays the browser's microphone audio, chat in both directions, hang-up reaches the CLI |
| `test_native_cli_calls_browser` | `telepathy-cli` calls the browser | the browser answers through the accept dialog, its microphone audio reaches the CLI, chat from the CLI, hang-up reaches the browser |
| `test_a_call_whose_prompt_fails_to_open_is_declined` | the CLI calls a browser that cannot load its ringing sound | the CLI hears a decline, and the browser can still call back |
| `test_browser_calls_browser` | two browser profiles | the call connects in both pages, chat in both directions, hang-up ends both |
| `test_two_tabs_of_one_browser_call_each_other` | two tabs of one browser, each on its own profile | the call connects, chat and hang-up reach the other tab, and neither tab receives the other's events |
| `test_closing_the_tab_hangs_up` | two tabs of one browser in a call | the call ends for the other tab at once and without an error |
| `test_closing_the_tab_withdraws_a_call_that_still_rings` | browser calls the CLI, and its tab closes | the CLI's prompt closes |
| `test_closing_the_tab_leaves_a_room` | a browser and the CLI in a room | they meet in it, and the CLI sees the browser leave when its tab closes |
| `test_a_sound_plays_without_a_request` | one browser | Mute and Deafen play a sound without asking the server for anything |
| `test_a_file_is_attached_sent_and_saved` | two browser profiles | a picked file is sent, and the other browser downloads the same bytes once its user saves it |
| `test_declined_call_releases_the_microphone` | browser calls the CLI, which declines | the microphone track the call opened ends |
| `test_hanging_up_while_ringing_releases_the_microphone` | browser calls the CLI and hangs up first | the track ends |
| `test_caller_leaving_during_setup_releases_the_microphone` | the CLI stops its session while the browser opens its microphone | the track ends |
| `test_held_incoming_call_releases_the_microphone` | a scripted caller closes its transport during browser microphone setup | the track ends while the accepted call is held |
| `test_failed_audio_worklet_releases_the_microphone` | browser calls the CLI, but its audio worklet fails to load | the track ends, the audio context closes and the worklet's URL is revoked |
| `test_call_moved_to_a_replacement_session_sends_audio` | the CLI's own dial replaces the session of an accepted call | the browser opens its microphone again and its audio reaches the CLI |
| `test_microphone_opened_too_late_for_its_call_closes` | the session is replaced while the browser still opens its microphone | the late track ends and the call keeps the one the replacement opened |
| `test_microphone_opened_too_late_for_a_held_call_closes` | the caller crashes and reconnects while the browser still opens its microphone | the late track ends while the call is held |
| `test_opening_the_app_leaves_the_microphone_closed` | one browser | starting the app requests no microphone, so the browser does not ask for it |
| `test_fonts_the_app_does_not_bundle_come_from_its_own_server` | one browser | a contact name in Arabic with an emoji loads both fonts from the app's own server, and none from Google |
| `test_declining_a_call_never_requests_the_microphone` | the CLI calls the browser, which declines | no microphone request while the call rings or after it |
| `test_call_after_refusing_the_microphone` | browser calls the CLI with the microphone refused, then allowed | a dialog says why the first call failed, and the second connects with audio |
| `test_accepting_a_call_but_refusing_the_microphone_ends_it` | the CLI calls a browser that accepts but refuses the microphone | the dialog says why, and the call ends on both sides |
| `test_hanging_up_while_the_browser_asks_for_the_microphone` | the user hangs up an outgoing and an accepted incoming call before answering the browser's prompt | both calls end at once, the next call connects, and answering the old prompts leaves no microphone open |
| `test_accepted_call_expires_while_the_browser_asks_for_the_microphone` | the CLI calls a browser that accepts but never answers the prompt | the call ends on both sides when the offer expires, and a late answer leaves no microphone open |
| `test_ending_an_audio_test_while_the_browser_asks_for_the_microphone` | one browser ends a Sound Test before answering the prompt | the test ends at once, and a late answer leaves no microphone open |
| `test_joining_a_room_after_refusing_the_microphone` | one browser joins a room with the microphone refused, then allowed | the dialog says why, and the second join opens the microphone |
| `test_audio_test_after_refusing_the_microphone` | one browser runs a Sound Test with the microphone refused, then allowed | the dialog says why, and the second test opens the microphone |
| `test_leaving_a_room_releases_the_microphone` | one browser in a room | the track ends |
| `test_ending_an_audio_test_releases_the_microphone` | one browser | the track ends |

`test_startup.py` covers the page around the app, with a few lines of JavaScript in place of
Flutter and the Rust core. It runs `startup.js` and `index.html` from `web/`, and checks that
`.github/scripts/smoke_web.py` refuses a build that does not start.

Chromium runs with a fake microphone that beeps once a second, so a call
carries real audio. The CLI reports the level of the audio it plays in its
`statistics` events, and a level above zero shows the browser's audio was
encoded, relayed and decoded.

Before the app loads, each page gets a wrapper around `getUserMedia` that counts
its calls and records the tracks the real one returned. The microphone tests read
that count and each track's `readyState`. The browser shows its recording indicator
until every track is `ended`. To stand in for a prompt that nobody has answered, a
test holds back what `getUserMedia` returned.

The suite runs the full Chromium in headless mode, because Playwright's default
headless shell cannot refuse a permission. A test refuses the microphone by taking
the permission away from the browser profile.

A test also fails when a page reports an uncaught error. A Rust panic in the
browser traps out of the current wasm call without running destructors, and
the page keeps running, so a panic can leave every assertion passing.

## How the browser reaches the test network

The web build has no UDP: it reaches peers only through the relay's WebSocket,
and it publishes and resolves addresses through PKARR over HTTP. Both run on
the host network, so the tests need no namespaces and no `sudo`. The CLI runs
on the host and uses the same relay and PKARR server.

The tests point each browser profile at the test relay
(`http://127.0.0.1:3340`) and PKARR server (`http://127.0.0.1:8080/pkarr`) by
seeding the app's network settings in `localStorage` before the first load.
The page is served with the production headers from `web/_headers`; the only
change adds those two local origins to the CSP's `connect-src`.

Flutter builds its accessibility tree only on request, so the tests enable it
first and then find controls by their accessible names (`Call icon`,
`Accept`, `Copy Peer ID`). A renamed label breaks the tests the same way it
changes what a screen reader announces.

## Running locally

Requirements: Docker with Compose v2, Python 3.12, `rustup`, `wasm-pack`,
and Flutter. `web/build_web.sh` installs the nightly toolchain it pins.
It also downloads the fonts that Flutter would otherwise load from Google.

```sh
python3 -m venv ~/.cache/telepathy-browser-tests-venv
~/.cache/telepathy-browser-tests-venv/bin/python -m pip install -r system-tests/requirements.txt
~/.cache/telepathy-browser-tests-venv/bin/python -m playwright install chromium
bash system-tests/build.sh --browser
./web/build_web.sh
flutter build web --debug --no-web-resources-cdn
system-tests/browser/run.sh ~/.cache/telepathy-browser-tests-venv/bin/python -m pytest system-tests/browser
```

`run.sh` starts Compose, waits for the relay and PKARR server, runs the
command, then saves `relay.log` and `dns.log` and stops Compose. It takes the
same lock as the system tests because both use the same fixed ports.
`--web-build` (or `BROWSER_TEST_WEB_BUILD`) points at another web build;
`BROWSER_TEST_CHROMIUM` selects a Chromium binary other than Playwright's.

The suite has its own `pytest.ini`: tests run one at a time, with no xdist
workers, iterations or automatic reruns, and a 300 second limit each. A run
takes about four minutes.

## CI

The `Browser Tests` workflow runs after `Build Flutter` and tests the web
build that job uploads (`telepathy_ubuntu-24.04_web`), so the suite checks
the same files a release would deploy.

## Artifacts

Each run writes a `run-*` directory under `BROWSER_TEST_ARTIFACTS_DIR`
(default `system-tests/browser/artifacts`) with the Compose logs. A failing
test adds its own directory with, for each page, a screenshot, the
accessibility tree (`*-semantics.yaml`) and the browser console, and for
each CLI its peer ID, stdout events and stderr log. A Rust panic in the
browser appears in the console as `RuntimeError: unreachable`. The release
wasm strips function names; to read the stack, rebuild with
`wasm-pack build --dev` and copy its `pkg` over the web build's.
