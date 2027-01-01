# Mutation and stress campaign, 2026-12-27

The campaign tested the code at `a485f97b` by changing it in small ways and checking that a test notices, and by running it under hostile input, forced timing and repetition. It covered every component that is not generated. The generated files `rust/telepathy-core/src/frb_generated.rs`, `lib/core/rust/` and `*.freezed.dart` were left out. The work is on the branch `codex/mutation-stress-campaign`.

## Result

It found 176 bugs, of which 174 are fixed. The other two are under [Open](#open). The numbers include unbounded growth that a peer can cause, nine findings marked as security, and bugs in the test harness and scripts. One bug has an ID in two areas, MS-AUDIO-16 and MS-TOOLING-29.

| Area | Components | High | Medium | Low | Missing or weak tests | Record |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| calls | `telepathy-core`: `call/`, `session/`, `messages.rs`, `error.rs` | 0 | 7 | 4 | 13 | [calls.md](calls.md) |
| rooms | `telepathy-core`: `room/`, `directory/`, `runtime/`, `internal.rs`, `frontend_events.rs`, `callbacks.rs` | 3 | 14 | 11 | 3 | [rooms.md](rooms.md) |
| audio | `telepathy-audio`, and `media/` in `telepathy-core` | 2 | 5 | 13 | 1 | [audio.md](audio.md) |
| video | `telepathy-core`: `video/`, `overlay`, `flutter`, `types.rs`, `lib.rs` | 1 | 3 | 7 | 2 | [video.md](video.md) |
| flutter | `lib/` and `test/` | 0 | 29 | 39 | 18 | [flutter.md](flutter.md) |
| tooling | `telepathy-cli`, `system-tests/`, `.github/scripts/`, `scripts/`, `web/`, `rust_builder/` and the platform runners | 2 | 12 | 24 | 20 | [tooling.md](tooling.md) |

Eleven flaky tests were found as well. Ten are fixed, and MS-VIDEO-11 is explained in its record.

The high ones:

| Finding | What happened |
| --- | --- |
| MS-AUDIO-02 | A call ended when the system moved its stream to another device |
| MS-AUDIO-04 | Clipped audio put the decoder out of step and played as noise for the listener |
| MS-ROOMS-01 | Shutdown waited forever for a room that was published between two lifetimes of the manager |
| MS-ROOMS-02 | A room member who came online more than about a minute after the other was never dialed |
| MS-ROOMS-37 | A browser and an installed app never met in a room |
| MS-VIDEO-05 | The Windows overlay leaked about 100 KiB for every frame it drew |
| MS-TOOLING-36 | `run-in-user-namespace.sh` started as root unmounted `/dev` and `/sys` of the machine |
| MS-TOOLING-55 | On Android 16 a call or room ends about 40 seconds after the app leaves the front. Open in [#195](https://github.com/chanderlud/telepathy/issues/195) |

`master` was merged on 2026-12-28 at `ca0716c6`, which brought the block list. The review of the merge found two more bugs, both in blocking a peer. A block waited behind an earlier save while the peer stayed connected (MS-FLUTTER-74), and a peer that had just answered held the call for up to ten seconds after it was blocked or its contact was removed (MS-CALLS-24).

`master` was merged again on 2026-12-30 at `373d1b08`, which brought #220. It looks contacts up over HTTPS and requires HTTPS for public servers. Its code was mutated and tested like the rest, and ran in an Android emulator, on macOS and in the iOS Simulator. That found 12 more bugs. In two cases a contact's Peer ID still crossed the network in plaintext, after a redirect to HTTP (MS-ROOMS-31) and to a contact with a public HTTP relay (MS-ROOMS-32). The other new ones are MS-ROOMS-30 and 33 to 36, MS-FLUTTER-82 to 84, and MS-TOOLING-56 and 70.

On 2026-12-31 the owner tried the web preview and reported swapped sounds (MS-FLUTTER-85), a late sound (MS-FLUTTER-86) and a call that outlives its tab (MS-CALLS-26). Testing the last one found MS-ROOMS-37.

What a peer could do to an app that does not answer events, for example a phone app in the background, is bounded now. MS-ROOMS-14, 20, 21 and 22 and MS-VIDEO-02 cover it, and the table under MS-ROOMS-20 lists every event with its bound.

## File names in the records

The records name each file as it was when they were written. After them the code was divided into smaller modules, without a change in what it does, so many files have moved since `a5caf95d`:

| In the records | Now |
| --- | --- |
| `rust/telepathy-core/src/internal/` | `src/engine/`, with a folder for what was one long file, for example `call/slot/` and `room/controller/` |
| `internal.rs`, `callbacks.rs` | `engine/handle/`, `engine/frontend_events/` |
| `media/audio.rs`, `media/device_thread.rs`, `messages.rs` | `engine/media/devices/`, `engine/session/messages/` |
| `rust/telepathy-audio/src/internal/` | `src/dsp/`, `src/processor/` |
| `core_integration_test/common.rs`, `room/lifecycle.rs`, `call/lifecycle.rs`, `call/accepted_offers.rs` | `harness/`, `room/`, `call/start/` and `call/glare/`, `call/scripted_call/` |
| `lib/core/utils/` | `lib/core/` by subject, `lib/widgets/`, `lib/controllers/` |
| `system-tests/tests/test_scenarios.py` | `tests/calls/`, `tests/rooms/`, `tests/sessions/`, and `harness/clients/` for the helpers |

A test kept its name when it moved, so `git grep <test name>` finds it.

## Mutants

| Area | Mutants | Caught, including timeouts | Do not compile or run here | Left, each with a class and a reason |
| --- | ---: | ---: | ---: | ---: |
| calls | 594 | 427 | 122 | 45 |
| rooms | 812 | 613 | 181 | 18 |
| audio | 1,932 | 1,540 | 248 | 144 |
| video | 658 | 464 | 178 | 16 |
| flutter, without styling values | 5,021 | 3,708 | 356 | 957 |
| tooling, the CLI | 196 | 139 | 54 | 3 |
| tooling, Python files | 3,239 | 2,657 | | 582 |

The runs were made at the commit each record names. Later fixes were checked with mutants built by hand. cargo-mutants cannot change code inside `select!` and other macros, so a last round went through the lines that no test ran and made mutants there by hand. It found four more bugs. Most of what is left in the Rust code is equivalent or belongs to another platform. In `lib/ui/` and the Python harness more is left that a test could catch, and the records list it.

## Tests

Run on Linux with retries and reruns turned off. The last column is the code of 2026-12-31 with `master` merged up to `373d1b08` and the fixes and the division into smaller modules that followed. That division moved 14 tests and the two skipped ones from the main suite to the core integration suite. The coverage was measured at `a2bf2e91`, before `master` was merged.

| Suite | At `a485f97b` | At the end |
| --- | --- | --- |
| Rust main suite | 474 passed, 2 skipped | 801 passed |
| Core integration suite | 345 passed | 478 passed, in each of 10 rounds, 2 skipped |
| Flutter tests | 611 passed, 2 skipped | 1,252 passed |
| Line coverage of `lib/` | 90.0% | 96.5% |
| Line coverage of the Rust production code | not measured | 96.9% |
| System tests | 124 passed, 3 skipped | 316 passed, 51 skipped |
| Browser tests | 24 passed | 74 passed |
| Script tests | 19 passed | 55 passed |

The system tests ran as a normal user through `run-in-user-namespace.sh`. The 51 that are skipped there test the launchers themselves or make namespaces of their own, and they passed outside it. The baselines of the system and browser tests were taken after the first fixes of the CLI, before the harness changed. `cargo fmt`, Clippy for the three packages with all targets and features, `dart format` and `flutter analyze` are clean, apart from seven older Clippy warnings in the tests and an example of `telepathy-audio`. The generated bindings match the code.

The Rust coverage counts the main and the core integration suite and leaves out the test modules. Most of the 502 lines that are left cannot run on Linux, only print, or belong to the CLI, which the system tests run in a process of its own. The records give the reasons.

## How it was done

Opus 5.6 and Fable 5.2 agents each owned an area. GLM 5.4 and Kimi K3.1 Pro agents ranked candidates before the work and then reviewed the commits. They reverted each fix to see its test fail and attacked it with cases of their own. They rejected two fixes and asked for changes to about fifty commits, and later rounds checked most of those changes. GLM read the whole production diff at the end.

On 2026-12-28 at about 04:00 UTC a run of the campaign broke `/dev` of the workspace (MS-TOOLING-36). Every result from 03:55 UTC until the restart was discarded and the runs were repeated.

## Open

- **MS-AUDIO-14.** On Windows a call ends when the default audio device changes. `cpal` 0.18.2 reports the change as an invalid stream, and 0.19.0 takes that back once it is released. [#218](https://github.com/chanderlud/telepathy/issues/218) tracks the upgrade.
- **Stored contacts and rooms that cannot be read.** The next save drops them, and the user is not told. The owner accepted this on 2026-12-28. [flutter.md](flutter.md) has the details.
- **Chat of earlier calls.** Messages that the frontend has not answered stay when their call ends. The limit is for each call. This is what [SEC-049](../2026-12-19-security-audit/SEC-049-unanswered-chat-deliveries-survive-call-teardown.md) left open.
- **Received files that wait.** They came with `master` in `b60f757d`. They are held in memory until the user saves them, up to 200 files or 128 MiB for each contact that was in a call, with no limit over all contacts. The app reminds the user once when the call ends and not when it is closed, so files that still wait are lost then. Both look intended and were left as they are.
- **MS-TOOLING-55.** On Android a call or room ends about 40 seconds after another app or the file picker is in front. [#195](https://github.com/chanderlud/telepathy/issues/195) has the plan, and the branch `fix/background-calls-195` is working on it. A service that was tried here kept a call for four minutes, see [tooling.md](tooling.md).
- **Rooms over a public relay.** The public relays let one app send about 50 kB/s. The sound of a room is no longer late there (MS-ROOMS-28), but a listener hears gaps, because a room sends more than that. Each of two members gets about 75 of 100 frames and each of five about 30. [#202](https://github.com/chanderlud/telepathy/issues/202) is about relays of our own.
- **Contacts after a lost network.** While the app is in front, contacts stay offline until retried when the network was away for more than about 30 seconds (MS-FLUTTER-79).
- **Contacts with a public HTTP relay of their own.** Dialing one no longer works, because it would show both Peer IDs to the network. The contact can still dial the app, until it updates or takes an HTTPS relay (MS-ROOMS-32). An HTTP relay in a private network is still used, also when only the contact has configured it.
- **Privacy Policy.** Its text has changed since its effective date, which is also `Terms.privacyVersion`. While both stay, nobody sees the notice of a changed policy (MS-TOOLING-82).
- **Platforms.** On 2026-12-29 the code ran on a Mac with macOS 27.3.1, in the iOS Simulator with iOS 27.3 and in an Android 16 emulator. No iPhone, no Android phone and no Windows machine was used, and the overlay ran under Wine. Not settled there are a change of the default output on a Mac (MS-AUDIO-02), the microphone of a Mac, and the earpiece, headphones and Bluetooth of an iPhone (MS-AUDIO-09 and 12).
- **Not covered.** Each record ends with what it could not cover.
