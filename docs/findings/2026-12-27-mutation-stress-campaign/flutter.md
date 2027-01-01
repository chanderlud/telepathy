# Flutter app: mutation and stress campaign

Area `flutter` of the campaign of 2026-12-27. It covers every file under `lib/` that is not generated, and the tests under `test/`. The base is `a485f97b` and the work is on the branch `codex/msc-flutter`.

## Result

| | |
| --- | --- |
| Findings | 81 IDs. 63 are production bugs, all fixed. 62 have a test that failed before the fix, and MS-FLUTTER-77 is a key that only macOS reads. 18 are missing or weak tests, all closed with tests. |
| Bugs of medium severity | 26. MS-FLUTTER-02, 03, 04, 05, 10, 11, 12, 30, 35, 40, 45, 48, 49, 52, 58, 62, 64, 65, 66, 67, 70, 74, 75, 76, 77 and 79 |
| Bugs of low severity | 37. All others |
| Security | Three findings, MS-FLUTTER-74, 76 and 77. Hostile text and file names from a peer were put through the chat (MS-FLUTTER-29) and stored data was damaged on purpose (MS-FLUTTER-12, 27, 48, 57 and 73). |
| Tests | 611 passed and 2 skipped at the base. 1,128 passed at `872a9d45`, and 14 more in Chrome. Line coverage of the files under `lib/` that are not generated went from 6,112 of 6,788 lines (90.0%) to 6,807 of 7,057 (96.5%). |
| Mutants | 5,021 mutants that are not styling values. 356 do not compile, 3,708 of the other 4,665 are caught (79%), and 957 are open. The first pass at the base caught 1,966 of 4,007 (49%). Every open mutant has a class and a reason below. |
| Accepted by the owner | Stored contacts and rooms that cannot be read are dropped by the next save. See the section on them. |
| After #220 | Three more bugs, MS-FLUTTER-82 to 84, one of medium severity. All are fixed and have a test that failed before. See [the section on #220](#the-network-notice-and-form-of-220). |

The fixes are also described in two notes under `docs/solutions/`. [Flutter work that finishes after its page, its call or its turn](../../solutions/runtime-errors/flutter-work-outlives-its-page-call-or-turn-2026-12-27.md) covers the races. [Flutter boundaries, orderings and long names that no test reached](../../solutions/ui-bugs/flutter-boundaries-orderings-and-long-names-2026-12-27.md) covers the rest.

## Method

**Baseline.** `flutter test --coverage --concurrency=6` at `a485f97b` gave 611 passed and 2 skipped in 4 min 36 s, with 6,112 of 6,788 lines covered (90.0%).

**Mutation.** Dart has no maintained mutation tool, so a script did the work. It is kept outside the repository. It blanks comments and strings and generates one mutant per place and operator. It compiles each mutant once and runs every test file that reaches the mutated line, according to a coverage map with one entry per test file. A failure counts when an earlier run saw the same file catch that mutant, or when the file fails again alone. A mutant that does not compile is unviable. A run far beyond the usual time of its tests is a timeout, which counts as caught.

| Operator | Change |
| --- | --- |
| `cond-false`, `cond-true` | A whole condition becomes `false` or `true` |
| `negate`, `logic`, `eq` | `!x` to `x`, the logical and/or operators swapped, `==` and `!=` swapped |
| `rel-boundary` | `<` to `<=` and the like |
| `arith`, `incdec`, `num`, `bool` | Operators swapped, a number moved by one, a boolean literal flipped |
| `member` | A call replaced by its opposite or removed, such as `first` to `last` or `.trim()` dropped |
| `del-stmt`, `del-assign`, `del-jump` | A statement, an assignment, or a `return`, `break` or `continue` removed |
| `unawait` | An `await` removed |

**First pass.** It ran at the base and caught 1,966 of the 4,007 mutants that it could judge (49%). It tried only the closest test files for the design system.

**Second pass.** It ran every mutant that is not a styling value against every test that reaches it, at `214cd415`. Tests were then written for the survivors that a user could notice, and the bugs found on the way were fixed.

**Run in between.** A run at `52ca4474` was stopped after 2,161 of 3,378 mutants, when the review asked for further changes. Its results count on the same terms as those of the second pass.

**Last pass.** It ran in two steps. At `1491eff2` a caught mutant kept its result when its file was still the same as in the second pass, and in a changed file every mutant was judged again. An open mutant met every test file that it had not met before or that had changed since. In `lib/ui/` it met only those that changed themselves, to keep the pass short. 1,145 mutants had to run. Two tests were improved after that, and the two mutants they are for were run again. At `ed8f37eb`, the last commit that changes the app, all 744 mutants of the six files it changes and of `app.dart` were judged once more. One of them led to the test in `872a9d45` and was run again with it. The pass assumes that a test which did not change still passes on a mutant that it passed on before.

**Styling values.** A number inside a padding, a size, a radius or a color counts as a styling value. There are 717. 21 of them ran in the second pass, and the first pass had tried one in eight. The rest were left out. 5 are caught, 0 do not compile and 16 survived.

**Browser.** 64 mutants lie in files that only the web build uses or on lines with `kIsWeb`. They ran in Chrome against the three browser suites. 32 are caught there and 5 do not compile.

**Faults of the tool.** These were found and corrected, and every result they touched was dropped and run again.

- The first pass called a line untested when the coverage map had no entry for exactly that line.
- Twice, two runners shared their working copies for a short time. A file lock now prevents it.
- Some test files change state that other files in the same process read, so a batch failed without the mutant being the cause. Those files now run alone.
- A line without coverage of its own met only the tests of the lines beside it, which can lie in another branch. It now meets every test that reaches the file. The switches and the accent in `repeatable: true` were called untested because of it.

## Mutants per file

| File | Mutants | Caught | Do not compile | Styling, not run | Open | What is open |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `app.dart` | 84 | 66 | 8 | 1 | 9 | await 4, guard 3, platform 2 |
| `controllers/audio_devices_controller.dart` | 48 | 45 | 0 | 0 | 3 | release 2, log 1 |
| `controllers/audio_settings_controller.dart` | 118 | 99 | 12 | 0 | 7 | equivalent 3, guard 2, log 1, redraw 1 |
| `controllers/chat_controller.dart` | 188 | 166 | 9 | 0 | 13 | named 6, equivalent 4, guard 3 |
| `controllers/chat_input_controller.dart` | 97 | 50 | 15 | 0 | 32 | platform 18, log 5, release 4, equivalent 2, guard 2, open 1 |
| `controllers/interface_controller.dart` | 10 | 9 | 1 | 0 | 0 |  |
| `controllers/network_settings_controller.dart` | 97 | 72 | 19 | 0 | 6 | guard 3, log 3 |
| `controllers/preferences_controller.dart` | 59 | 52 | 5 | 0 | 2 | log 1, redraw 1 |
| `controllers/profiles_controller.dart` | 371 | 238 | 53 | 0 | 80 | log 37, guard 31, equivalent 8, redraw 3, named 1 |
| `controllers/state_controller.dart` | 221 | 210 | 0 | 0 | 11 | guard 7, equivalent 2, release 1, style 1 |
| `controllers/statistics_controller.dart` | 21 | 19 | 0 | 0 | 2 | equivalent 2 |
| `core/constants/app_constants.dart` | 10 | 4 | 0 | 0 | 6 | style 4, named 2 |
| `core/constants/audio_constants.dart` | 12 | 10 | 0 | 0 | 2 | named 2 |
| `core/constants/network_constants.dart` | 1 | 1 | 0 | 0 | 0 |  |
| `core/constants/overlay_constants.dart` | 9 | 9 | 0 | 0 | 0 |  |
| `core/core_event_handler.dart` | 59 | 40 | 17 | 0 | 2 | log 1, release 1 |
| `core/rust_init_web.dart` | 2 | 0 | 0 | 0 | 2 | entry point 2 |
| `core/testing/mock_backend.dart` | 81 | 41 | 1 | 1 | 38 | test aid 38 |
| `core/testing/mock_overlay.dart` | 3 | 0 | 0 | 0 | 3 | test aid 3 |
| `core/utils/clipboard_extensions.dart` | 6 | 6 | 0 | 0 | 0 |  |
| `core/utils/console.dart` | 30 | 24 | 3 | 0 | 3 | named 2, equivalent 1 |
| `core/utils/dialog_utils.dart` | 41 | 25 | 1 | 1 | 14 | guard 7, log 4, release 2, style 1 |
| `core/utils/file_name.dart` | 20 | 18 | 0 | 0 | 2 | equivalent 2 |
| `core/utils/file_utils_native.dart` | 29 | 20 | 2 | 0 | 7 | log 4, await 1, equivalent 1, guard 1 |
| `core/utils/file_utils_web.dart` | 5 | 5 | 0 | 0 | 0 |  |
| `core/utils/format_utils.dart` | 34 | 32 | 2 | 0 | 0 |  |
| `core/utils/frontend_errors.dart` | 11 | 11 | 0 | 0 | 0 |  |
| `core/utils/incoming_call.dart` | 14 | 12 | 1 | 0 | 1 | guard 1 |
| `core/utils/io_shim_native.dart` | 2 | 1 | 0 | 0 | 1 | platform 1 |
| `core/utils/io_shim_stub.dart` | 13 | 9 | 2 | 0 | 2 | open 2 |
| `core/utils/layout_context.dart` | 5 | 5 | 0 | 0 | 0 |  |
| `core/utils/microphone_permission.dart` | 12 | 9 | 1 | 0 | 2 | log 2 |
| `core/utils/room_format_utils.dart` | 24 | 18 | 1 | 0 | 5 | guard 4, equivalent 1 |
| `core/utils/shell_runner_native.dart` | 4 | 4 | 0 | 0 | 0 |  |
| `core/utils/shell_runner_web.dart` | 2 | 2 | 0 | 0 | 0 |  |
| `core/utils/sound_effects.dart` | 5 | 3 | 2 | 0 | 0 |  |
| `core/utils/turn_queue.dart` | 6 | 4 | 2 | 0 | 0 |  |
| `core/utils/unseen_call.dart` | 9 | 7 | 0 | 0 | 2 | await 1, log 1 |
| `core/utils/update_checker.dart` | 35 | 32 | 0 | 1 | 2 | equivalent 2 |
| `driver_main.dart` | 1 | 0 | 0 | 0 | 1 | entry point 1 |
| `main.dart` | 51 | 15 | 2 | 0 | 34 | entry point 34 |
| `mock_main.dart` | 24 | 0 | 0 | 0 | 24 | entry point 24 |
| `models/chat_entry.dart` | 8 | 3 | 4 | 0 | 1 | equivalent 1 |
| `models/overlay_config.dart` | 1 | 0 | 1 | 0 | 0 |  |
| `models/profile.dart` | 1 | 0 | 1 | 0 | 0 |  |
| `models/room.dart` | 3 | 2 | 1 | 0 | 0 |  |
| `models/temporary_config.dart` | 1 | 0 | 1 | 0 | 0 |  |
| `screens/home/home_page.dart` | 24 | 5 | 0 | 18 | 1 | style 1 |
| `screens/settings/header.dart` | 10 | 2 | 0 | 8 | 0 |  |
| `screens/settings/logs.dart` | 3 | 2 | 0 | 1 | 0 |  |
| `screens/settings/menu.dart` | 20 | 3 | 0 | 14 | 3 | style 2, guard 1 |
| `screens/settings/sections/audio_settings.dart` | 184 | 116 | 15 | 38 | 15 | equivalent 5, guard 3, log 2, platform 2, redraw 2, await 1 |
| `screens/settings/sections/audio_video.dart` | 9 | 4 | 0 | 2 | 3 | platform 3 |
| `screens/settings/sections/general.dart` | 42 | 25 | 4 | 10 | 3 | await 1, platform 1, release 1 |
| `screens/settings/sections/networking.dart` | 258 | 195 | 14 | 20 | 29 | guard 12, release 6, equivalent 4, style 4, platform 3 |
| `screens/settings/sections/overlay/color_picker_dialog.dart` | 2 | 2 | 0 | 0 | 0 |  |
| `screens/settings/sections/overlay/overlay_position_widget.dart` | 115 | 91 | 2 | 8 | 14 | equivalent 12, guard 1, style 1 |
| `screens/settings/sections/overlay/overlay_settings.dart` | 70 | 54 | 0 | 12 | 4 | guard 3, await 1 |
| `screens/settings/sections/profiles.dart` | 103 | 73 | 4 | 18 | 8 | log 3, style 2, equivalent 1, redraw 1, release 1 |
| `screens/settings/sections/screenshare_settings.dart` | 85 | 71 | 2 | 11 | 1 | guard 1 |
| `screens/settings/view.dart` | 140 | 91 | 3 | 13 | 33 | guard 15, style 13, platform 2, release 2, await 1 |
| `ui/components/tp_button.dart` | 73 | 38 | 8 | 19 | 8 | style 7, open 1 |
| `ui/components/tp_color_picker.dart` | 281 | 174 | 10 | 55 | 42 | style 16, redraw 12, guard 6, equivalent 3, open 2, release 2, named 1 |
| `ui/components/tp_context_menu.dart` | 260 | 164 | 23 | 17 | 56 | equivalent 25, guard 20, redraw 6, release 3, open 1, style 1 |
| `ui/components/tp_dialog.dart` | 38 | 20 | 0 | 10 | 8 | style 4, open 2, guard 1, named 1 |
| `ui/components/tp_field_frame.dart` | 84 | 38 | 1 | 1 | 44 | style 27, redraw 13, guard 2, named 1, release 1 |
| `ui/components/tp_icon.dart` | 3 | 2 | 0 | 1 | 0 |  |
| `ui/components/tp_icon_button.dart` | 43 | 24 | 0 | 10 | 9 | style 8, open 1 |
| `ui/components/tp_misc.dart` | 40 | 20 | 1 | 9 | 10 | style 7, redraw 3 |
| `ui/components/tp_select.dart` | 80 | 48 | 0 | 7 | 25 | open 8, equivalent 6, style 5, named 4, guard 1, release 1 |
| `ui/components/tp_selectable_text.dart` | 14 | 7 | 4 | 0 | 3 | await 1, open 1, release 1 |
| `ui/components/tp_slider.dart` | 189 | 134 | 8 | 11 | 36 | redraw 12, style 9, guard 8, equivalent 3, named 2, open 2 |
| `ui/components/tp_surface.dart` | 3 | 2 | 0 | 0 | 1 | style 1 |
| `ui/components/tp_switch.dart` | 82 | 44 | 2 | 7 | 29 | open 17, equivalent 4, style 4, named 3, guard 1 |
| `ui/components/tp_tabs.dart` | 63 | 41 | 5 | 1 | 16 | open 5, guard 4, redraw 3, named 2, release 2 |
| `ui/components/tp_text_field.dart` | 174 | 117 | 0 | 13 | 44 | open 21, style 12, release 5, redraw 4, guard 2 |
| `ui/components/tp_text_magnifier.dart` | 25 | 12 | 0 | 5 | 8 | open 4, platform 2, style 2 |
| `ui/components/tp_text_selection.dart` | 47 | 18 | 2 | 10 | 17 | open 9, style 5, named 2, redraw 1 |
| `ui/components/tp_toast.dart` | 73 | 35 | 8 | 11 | 19 | open 13, release 4, guard 1, style 1 |
| `ui/components/tp_tooltip.dart` | 23 | 12 | 0 | 6 | 5 | open 5 |
| `ui/foundation/tp_density.dart` | 10 | 2 | 4 | 4 | 0 |  |
| `ui/foundation/tp_focus_ring.dart` | 22 | 12 | 1 | 1 | 8 | redraw 8 |
| `ui/foundation/tp_platform.dart` | 7 | 7 | 0 | 0 | 0 |  |
| `ui/foundation/tp_pressable.dart` | 53 | 41 | 0 | 0 | 12 | open 9, redraw 2, guard 1 |
| `ui/foundation/tp_state_overlay.dart` | 3 | 1 | 0 | 0 | 2 | guard 1, style 1 |
| `ui/shell/tp_page_route.dart` | 78 | 53 | 0 | 8 | 17 | open 6, guard 5, style 5, release 1 |
| `ui/shell/tp_scroll_behavior.dart` | 5 | 0 | 0 | 3 | 2 | style 2 |
| `ui/theme/tp_color_utils.dart` | 20 | 2 | 0 | 15 | 3 | guard 3 |
| `ui/theme/tp_colors.dart` | 47 | 2 | 3 | 41 | 1 | style 1 |
| `ui/theme/tp_metrics.dart` | 21 | 0 | 0 | 18 | 3 | style 3 |
| `ui/theme/tp_theme.dart` | 11 | 5 | 5 | 1 | 0 |  |
| `ui/theme/tp_typography.dart` | 27 | 1 | 0 | 26 | 0 |  |
| `widgets/call/call_controls.dart` | 91 | 49 | 10 | 25 | 7 | platform 3, guard 2, named 1, release 1 |
| `widgets/call/call_details_widget.dart` | 21 | 4 | 0 | 14 | 3 | style 3 |
| `widgets/call/room_details_widget.dart` | 40 | 8 | 4 | 23 | 5 | guard 2, open 2, style 1 |
| `widgets/chat/attachment_list.dart` | 8 | 3 | 2 | 2 | 1 | style 1 |
| `widgets/chat/attachment_menu.dart` | 37 | 9 | 9 | 0 | 19 | platform 10, open 6, log 3 |
| `widgets/chat/chat_widget.dart` | 49 | 31 | 4 | 7 | 7 | release 3, style 2, equivalent 1, guard 1 |
| `widgets/chat/message_item.dart` | 14 | 3 | 0 | 10 | 1 | equivalent 1 |
| `widgets/chat/selected_attachments.dart` | 25 | 10 | 0 | 12 | 3 | open 3 |
| `widgets/common/audio_level.dart` | 34 | 22 | 2 | 7 | 3 | equivalent 1, named 1, redraw 1 |
| `widgets/common/gradient_chart.dart` | 42 | 23 | 1 | 6 | 12 | redraw 6, style 4, equivalent 1, guard 1 |
| `widgets/contacts/add_entry_dialog.dart` | 183 | 116 | 15 | 40 | 12 | release 6, guard 3, style 2, named 1 |
| `widgets/contacts/call_start_lifecycle.dart` | 40 | 37 | 2 | 0 | 1 | guard 1 |
| `widgets/contacts/contact_row_style.dart` | 3 | 0 | 0 | 3 | 0 |  |
| `widgets/contacts/contact_widget.dart` | 102 | 73 | 4 | 18 | 7 | guard 4, await 1, redraw 1, release 1 |
| `widgets/contacts/contacts_list.dart` | 56 | 8 | 5 | 28 | 15 | style 8, named 7 |
| `widgets/contacts/room_widget.dart` | 92 | 67 | 0 | 14 | 11 | guard 6, await 2, redraw 1, release 1, style 1 |
| `widgets/contacts/snap_scroll_physics.dart` | 30 | 28 | 1 | 0 | 1 | equivalent 1 |
| `widgets/contacts/sorted_contacts_list.dart` | 18 | 13 | 1 | 0 | 4 | redraw 3, equivalent 1 |
| `widgets/home/home_tab_view.dart` | 1 | 1 | 0 | 0 | 0 |  |
| **Total** | **5738** | **3713** | **356** | **696** | **973** | |

The table has one row per file that got at least one mutant. Paths are below `lib/`, and generated code is left out. "Caught" includes the mutants that timed out. "Open" includes styling values that ran and survived.

## What is open, by class

The last column of the table uses these classes. They were assigned from reading the survivors, partly by a pattern in the line, such as `dispose()` or a painter's repaint condition, so a single mutant can sit in the wrong class.

| Class | Mutants | Kind | Reason |
| --- | ---: | --- | --- |
| guard | 176 | second check | The state that the check or the reset is for is already ruled out by another one, or by the way the app calls the code. Examples are the `!mounted` checks after a dialog that covers the page, the two guards at the start of a network save whose button is not shown then, the branches for a profile ID that is not in the list, and the default for a missing `MediaQuery`. |
| style | 172 | by design | A distance, size, radius, color or weight, or the geometry of something painted, moved by a small amount. |
| open | 121 | weak or missing test | A test runs the line and passes with the mutant, or no test runs it. The largest groups follow below. |
| equivalent | 98 | equivalent | No input gives a different result. Examples are a comparison where both sides give the boundary value, a sum that the next clamp or modulo undoes, the starting value of a counter that is only compared for equality, `growable: false`, `BytesBuilder(copy: false)` and the check for a video source when there is only one. |
| redraw | 84 | equivalent on screen | The condition only decides whether something is painted, sorted or announced once more. Where a control stands alone, the tests check that it repaints. Inside a larger control the parts share one layer and are painted together. |
| log | 68 | equivalent for behavior | The removed statement writes to the debug console and does nothing else. |
| entry point | 61 | missing test | In `main.dart`, `mock_main.dart`, `driver_main.dart` and `rust_init_web.dart`, which need the real bridge and a window. The Linux app was started and used briefly instead. `startBackend` in `main.dart` has tests. |
| release | 52 | equivalent in a test | A removed `dispose`, `removeListener`, timer cancel or reset to null. A test cannot see it without leak tracking. |
| platform | 47 | unreachable on this platform | Behind `kIsWeb`, `Platform.is…`, or `ClipboardEvents.instance`, which is null outside the web, and not caught in the browser run either. |
| test aid | 41 | by design | In the mock backend and the mock overlay, which tests and the demo use. |
| named | 39 | by design | A limit that the tests refer to by its name, so the expectation moves with the value. |
| await | 14 | equivalent | An `await` was removed where nothing after it needs the result. Each was judged on its own. Most are the last statement of their function. `startManager` returns before the manager runs. |

No open mutant points to a production bug. The ones of the class "open" are in these places.

| Files | Mutants | What survives |
| --- | ---: | --- |
| `ui/components/tp_text_field.dart` | 21 | Selection handles and the toolbar on touch platforms, the caret of iOS, and a field whose controller or focus node is replaced. |
| `ui/components/tp_switch.dart` | 17 | What a drag leaves for the next drag, and a switch that is disabled in the middle of one. |
| `ui/components/tp_toast.dart` | 13 | A toast that is dismissed while it fades, and one without a host of its own. |
| `ui/components/tp_text_magnifier.dart`, `ui/components/tp_text_selection.dart` | 13 | Where handles, toolbar and magnifier stand on a touch screen, near the edges. |
| `ui/foundation/tp_pressable.dart` | 9 | The disabled and selected states handed to a builder. |
| `ui/components/tp_select.dart` | 8 | Keys on a disabled select, one that is disabled while open, and its place in the Tab order. |
| `ui/shell/tp_page_route.dart` | 6 | A second pointer or another button during the swipe back. |
| `widgets/chat/attachment_menu.dart` | 6 | The commands that show a file in its folder. See "What was not covered". |
| All other files | 28 | One to 5 mutants per file. Most are flags for the Tab order or for grouping in a screen reader. |

## Findings

### MS-FLUTTER-01. The loss window holds 101 samples and scales to a stale maximum

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/statistics_controller.dart`, `setStatistics` |
| Status | Fixed in `dfd069b1` |

**Mechanism.** The window starts with 100 entries and dropped its oldest one only when it already held more than 100, so it stayed at 101. The cached maximum was recomputed after the oldest sample left and before the newest one was added. When the largest sample left in an update that brought a smaller loss, the maximum fell below a value in the window, down to 0.

**Trigger.** Any call longer than 100 statistics updates, with a loss spike followed by a smaller loss 101 updates later.

**Reproduction.** `the loss window keeps its size and always ends with the newest sample` and `the scale follows the largest loss in the window and never drops to 0` in `test/controllers/statistics_controller_test.dart`. Before the fix the first failed with a length of 101 and the second with a maximum of 9 where 3 was the largest sample.

**Fix.** The oldest sample leaves on every update, and the maximum is taken once the newest sample is in, never below 1. Kimi candidate F4, confirmed.

### MS-FLUTTER-02. Online contacts are not sorted by name

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/widgets/contacts/sorted_contacts_list.dart`, `_sortContacts` |
| Status | Fixed in `494cbb29` |

**Mechanism.** The comparison returned a name order only when two statuses were equal. `SessionStatus.connected` carries the remote address, so two connected contacts were never equal and each order of the pair returned -1. Inactive and unknown contacts compared as 0. The sort left such contacts in insertion order.

**Trigger.** Two or more contacts online at once, or a mix of contacts whose session failed and contacts that were never dialled.

**Reproduction.** `contacts that are online come first, by name` and `offline contacts are in one group, by name` in `test/widgets/contacts/sorted_contacts_list_test.dart`. Before the fix the list read Zoë, Amélie, Bashir.

**Fix.** Contacts get a rank of connected, connecting or offline and are sorted by name within a rank.

### MS-FLUTTER-03. A settings page exactly 600 px wide has no menu

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/screens/settings/view.dart` |
| Status | Fixed in `8574a2d2` |

**Mechanism.** The page compared its width with 600 in ten places, as wide with `>` and as narrow with `<`. At exactly 600 it started with the menu closed, kept 200 px for it, and showed no menu button, because the header only shows one on a narrow page.

**Trigger.** A window or device exactly 600 logical pixels wide, such as a 7 inch tablet in portrait.

**Reproduction.** `a page exactly 600 px wide has the narrow menu` in `test/screens/settings/view_test.dart`. Before the fix the content started 272 px from the left and no Menu button existed.

**Fix.** One getter decides, and the page is narrow up to `AppConstants.wideLayoutBreakpoint`, as the home page is.

### MS-FLUTTER-04. A long profile name pushes the buttons out of its row

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/screens/settings/sections/profiles.dart` |
| Status | Fixed in `4f4baba2` |

**Mechanism.** The name was a plain `Text` in a `Row` beside a `Spacer`, and nothing limits the length of a profile name. A long name overflowed the row by its full width and moved Set Active, Copy Peer ID and Delete out of view.

**Trigger.** A profile name longer than the row, about 60 characters at the default width.

**Reproduction.** `a long profile name leaves the buttons of its row in reach` in `test/screens/settings/sections/profiles_test.dart`. Before the fix the row overflowed by 1224 px and the Delete button ended at x = 2013 on an 800 px page.

**Fix.** The name is an `Expanded` child with an ellipsis.

### MS-FLUTTER-05. A six-digit primary color makes the accent transparent

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/screens/settings/sections/general.dart` |
| Status | Fixed in `fa69273e` |

**Mechanism.** The field parsed any run of hex digits as an ARGB value and applied it on every keystroke. Six digits, the usual way to write a color, leave the alpha byte at 0. Typing an eight-digit value passed through seven transparent colors on the way.

**Trigger.** Typing `#1e88e5`, or editing the existing value one character at a time.

**Reproduction.** `a six-digit color is opaque, and a partly typed one is refused` in `test/screens/settings/sections/general_test.dart`. Before the fix the color was 0x001e88e5.

**Fix.** The field uses `TpColorPicker.parseHex`. Three or six digits are opaque, eight carry their opacity, and other lengths show the error (`fa69273e`, `1513d21a`).

### MS-FLUTTER-06. The end of a call is reported after its sound loads, into whatever call is on screen

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/core/core_event_handler.dart`, `_callState` |
| Status | Fixed in `f7995492` and `9ff8e559` |

**Mechanism.** The CallEnded branch ended the call, awaited the call-ended sound asset, and only then showed the reason and played the sound, without looking at the screen again.

**Trigger.** A call that starts while the asset of the previous call loads. The asset loads in milliseconds, so this needs a slow platform thread.

**Reproduction.** `the reason a call ended shows at once, and its sound stays out of the next call` in `test/core/core_event_handler_test.dart`, with the asset held by a `Completer`. Before the fix the dialog was missing until the asset loaded.

**Fix.** The reason is shown before the wait, and the sound is skipped when another call is live after it. Kimi candidate F2, confirmed. Review (KIMI-FLUTTER-01) then showed that starting playback waits once more, for the output device. `9ff8e559` repeats the check once playback has started and cancels a sound that is stale by then. Two tests in the same file hold the playback open.

### MS-FLUTTER-07. A second IncomingCallClosed throws

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/core/core_event_handler.dart`, `_incomingCallClosed` |
| Status | Fixed in `55bd466b` |

**Mechanism.** An offer stays in the map of prompts until its prompt has closed, which waits for the ringtone. A second close event in that time called `complete` on a completed completer.

**Trigger.** The backend reporting the end of one offer twice before the prompt opened.

**Reproduction.** `an offer that is reported as ended twice is declined once` in `test/core/core_event_handler_test.dart`. Before the fix the handler threw `Bad state: Future already completed`.

**Fix.** The completer is completed only once.

### MS-FLUTTER-08. A device list arriving after disposal changes a disposed controller

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/audio_devices_controller.dart`, `updateDevices` |
| Status | Fixed in `868e7cb7` |

**Mechanism.** Disposal cancels the timer and leaves a request already sent to `listDevices` running. Its result changed the lists and called `notifyListeners` on the disposed notifier. The assertion was caught by the method itself and logged as a failed update.

**Trigger.** Disposing the controller during a refresh. The app keeps one instance for its lifetime, so this was reachable in tests and at shutdown only.

**Reproduction.** `a device list that arrives after disposal changes nothing` in `test/controllers/audio_devices_controller_test.dart`.

**Fix.** The method returns after the wait when the controller was disposed. Kimi candidate F3. The mechanism is confirmed, and the claimed crash is refuted, because the assertion was caught.

### MS-FLUTTER-09. The add dialog uses its fields after it closed

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/widgets/contacts/add_entry_dialog.dart`, `_pastePeerId` and `_pasteRoomDetails` |
| Status | Fixed in `12a92d88` |

**Mechanism.** Both awaited the clipboard and then wrote to a `TextEditingController` and called `setState` with no `mounted` check.

**Trigger.** Closing the dialog while the system reads the clipboard.

**Reproduction.** `a clipboard that answers after the contact form closed is ignored` and its room twin in `test/widgets/contacts/add_entry_dialog_test.dart`. Before the fix they threw "A TextEditingController was used after being disposed" and "setState() called after dispose()".

**Fix.** Both return when the form is no longer mounted.

### MS-FLUTTER-10. Drafts attached in one millisecond share a name

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/controllers/chat_controller.dart`, `_uniqueName` |
| Status | Fixed in `caabc1cb` |

**Mechanism.** A draft is named after its file with the time in milliseconds, and `removeAttachment` and `messageSent` find drafts by that name. Files with one name read within a millisecond got the same draft name.

**Trigger.** Pasting or picking several files with one name, such as images copied from an application that names them all the same.

**Reproduction.** `files with one name attached in the same millisecond stay apart` in `test/controllers/chat_controller_test.dart`. Before the fix 30 drafts had fewer than 30 names.

**Fix.** A counter follows the time when the name is already in the draft.

**After the merge.** `6a537695` on `master` numbers the names instead, as in "scan (1).png", and that code took the place of this fix. The test is now `many files with one name stay apart`.

### MS-FLUTTER-11. A volume change waits for its preference write

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/widgets/call/call_controls.dart` and `lib/controllers/audio_settings_controller.dart` |
| Status | Fixed in `dd7005bf` |

**Mechanism.** The three sliders of the call controls awaited the preference write before they gave the value to the backend, and the controller notified after the write. A slow write delayed the live value and the slider. A failed write dropped the value and left an unhandled error.

**Trigger.** A slow or failing preference store during a call.

**Reproduction.** The group `a slider` in `test/widgets/call/call_controls_test.dart`, six tests over a store that holds or fails writes.

**Fix.** The backend gets the value first. The controller notifies when a value changes and logs a failed write. Kimi candidate F1. The delayed and failed paths are confirmed. The claim that the store itself completes writes out of order was not reproduced, because a platform channel answers in order. The order of two writes is MS-FLUTTER-30.

### MS-FLUTTER-12. Stored screenshare settings that are not base64 stop the app at startup

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/controllers/network_settings_controller.dart`, `loadScreenshareConfig` |
| Status | Fixed in `e8f47458` |

**Mechanism.** `base64Decode` threw a `FormatException` out of `init`, which `main` awaits before `runApp`. The core falls back to defaults for unreadable bytes, and never saw them.

**Trigger.** A `screenshareConfigBuffer` preference that was cut off or edited.

**Reproduction.** `an unreadable stored screenshare configuration starts as a new one` in `test/core/network_settings_test.dart`.

**Fix.** Text that is not base64 is logged and treated as nothing stored.

### MS-FLUTTER-13. A contact or room can be renamed to nothing

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/widgets/contacts/contact_widget.dart` and `lib/widgets/contacts/room_widget.dart` |
| Status | Fixed in `d5aab103` |

**Mechanism.** The contact editor wrote every keystroke to the contact, and the room editor saved its field unchecked. The add forms refuse a blank name and a room name over 256 characters. `parseRoomDetails` refuses details without a name, so a room renamed to nothing could no longer be shared.

**Trigger.** Clearing the name field of a contact, or saving a room with a blank or overlong name.

**Reproduction.** `a nickname field left blank keeps the name` and `a room keeps its name when the new one is blank or too long` in `test/widgets/contacts/contact_room_dialogs_test.dart`.

**Fix.** A blank contact field leaves the name alone. A room name is trimmed and checked like one in the add form.

### MS-FLUTTER-14. A rounded number of three digits gains a zero

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/core/utils/format_utils.dart`, `roundToTotalDigits` |
| Status | Fixed in `1b7c35a3` |

**Mechanism.** The result was padded with zeros to four characters. Only a three-digit number without a fraction is shorter, so 123 became 1230.

**Trigger.** A rate of 100 or more of its unit. `formatBandwidth` changes unit below that until 100 GB, so the app did not show it.

**Reproduction.** `a number with three digits or more keeps its size` in `test/core/utils/format_utils_test.dart`.

**Fix.** The padding is removed.

### MS-FLUTTER-18. Two changes to the custom ringtone can run at once

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/preferences_controller.dart` |
| Status | Fixed in `fa7a7832`, with `6cb12577` and `b73af34c` |

**Mechanism.** A selection writes one temporary file, sets the backend ringtone and the setting, and renames the file. Nothing made a second selection or a removal wait. The settings button allows one change at a time through a flag in its State, which a new State does not have.

**Trigger.** Starting a ringtone change, leaving the Audio and Video section during a slow conversion, coming back and choosing again.

**Reproduction.** The group `a change made while another is still being saved` in `test/controllers/preferences_controller_test.dart`. Before the fix the second selection failed with `PathNotFoundException`, and a removal during a selection left the ringtone set in memory.

**Fix.** Selections, removals and the startup restore run one after the other. Kimi candidate F5, confirmed. Review (KIMI-FLUTTER-03) showed that the test of a second selection could pass without the queue. `b73af34c` moved the turns into `TurnQueue`, which has tests of its own, and the overlap tests now read a state that only a turn explains.

### MS-FLUTTER-19. The screenshare section rebuilds itself after it closed

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/screenshare_settings.dart` |
| Status | Fixed in `e0cbd910` |

**Mechanism.** Save awaited the backend check and then called `setState` in both outcomes.

**Trigger.** Leaving the settings while Save shows Verifying.

**Reproduction.** The two `Save that is ... after the page closed` tests in `test/screens/settings/sections/screenshare_settings_test.dart`.

**Fix.** Both outcomes check that the section is mounted. A configuration the backend took is stored either way.

### MS-FLUTTER-20. A profile that could not be saved is not reported

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/profiles.dart` |
| Status | Fixed in `d80dc509` |

**Mechanism.** Create closed the dialog and dropped the future of `createProfile`. A failed write left no profile, no message and an unhandled error.

**Trigger.** Secure storage refusing a write, such as a locked keyring.

**Reproduction.** `a profile that cannot be saved is reported` in `test/screens/settings/sections/profiles_test.dart`.

**Fix.** The page shows a toast when the save fails.

### MS-FLUTTER-21. The overlay section rebuilds itself after it closed

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/overlay/overlay_settings.dart` (Windows) |
| Status | Fixed in `26f65a7f` |

**Mechanism.** Enable and Disable awaited the system and then called `setState`.

**Trigger.** Leaving the overlay section while the system switches the overlay.

**Reproduction.** `a switch the system finishes after the section closed is kept` in `test/screens/settings/sections/overlay/overlay_settings_test.dart`.

**Fix.** The new state is stored either way, and the section is rebuilt only while mounted.

### MS-FLUTTER-22. An overlay placed for a larger screen cannot be moved back

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/overlay/overlay_position_widget.dart` (Windows) |
| Status | Fixed in `58b1b458` |

**Mechanism.** The position box was drawn at the stored place scaled to the preview. A place beyond the current screen put the box outside the preview, where it is clipped and cannot be hit.

**Trigger.** An overlay position saved on a larger or differently arranged monitor.

**Reproduction.** `an overlay stored outside the screen can be dragged back` in `test/screens/settings/sections/overlay/overlay_settings_test.dart`.

**Fix.** The box is drawn at the nearest edge of the preview.

### MS-FLUTTER-30. Two saves of one setting can land in either order

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/controllers/audio_settings_controller.dart`, `preferences_controller.dart`, `interface_controller.dart` and `network_settings_controller.dart` |
| Status | Fixed in `67f06033`, `4782a09f`, `0b4e22dc` and `987312dc` |

**Mechanism.** Each change of a setting started its own write to the preference store. The store gives no order to two writes that are out at once, so the older value could land last and come back at the next start. A device id is written together with its name, and the codec and overlay settings write several keys per change, so two changes could leave keys of both in the store. The three preference switches and the accent color changed in memory only after their write. The control did not move until the disk answered, and it never moved when the write failed, while the backend already had the new value. A second save of the network settings during a slow first one was stored and then undone when the first was refused, while the backend kept the second.

**Trigger.** Two changes of one setting while the store is slow. Dragging a volume slider and typing an accent color cause this on every step. The network case needs a save, a page change and a second save before the first restart has finished.

**Reproduction.** `changes are saved one at a time, so the newest is the one that stays` in `audio_settings_controller_test.dart`. `a switch is in use before it is saved, and saves take turns` and `a switch that cannot be saved is still in use, and the failure logged` in `preferences_controller_test.dart`. The two accent tests with the same wording in `interface_controller_test.dart`. `codec and overlay changes are saved one at a time` and `a second save of the network settings waits for the first` in `network_settings_controller_test.dart`. They use `test/support/parked_preferences.dart`, a store that finishes each write only when the test lets it. Before the fix three writes were out at once where the audio test expected one, the accent listener had heard nothing where it expected two changes, and two network saves were at the backend at once.

**Fix.** Each controller sends its writes through a `TurnQueue` (`lib/core/utils/turn_queue.dart`), so they reach the store in the order of the changes. The switches and the accent notify when they change, and a write that fails is logged. The audio part was found in review of `dd7005bf` as KIMI-FLUTTER-02. The other three controllers had the same shape and were fixed with it.

### MS-FLUTTER-35. A second screenshare save undoes parts of the first

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/screens/settings/sections/screenshare_settings.dart`, the Save button |
| Status | Fixed in `8b473559` |

**Mechanism.** The page read the stored recording settings once, in `initState`. `ScreenshareConfig.recording_config` in the core returns a copy, so the page kept the values from before any save. A save cleared the edit, and the framerate and the bitrate fell back to that old copy on screen. The next edit was filled from the old copy too, so a second save sent the old value of every option that the user had not touched again.

**Trigger.** Two saves in one visit to the screenshare options. Saving 60 FPS and then changing only the capture device stored 30 FPS again.

**Reproduction.** `a second save keeps what the first one stored` and `hands the chosen values to the backend and stores them` in `test/screens/settings/sections/screenshare_settings_test.dart`. The fake configuration now reports the values it took, as the core does. Before the fix the second save carried `(h264, ddagrab, 2000000, 30, null)` where 60 was expected, and the framerate select read 30 FPS after 60 was saved. The old fake always reported no stored settings, and one test expected the framerate to return to 30 because of it.

**Fix.** The page reads the stored settings again once the backend has taken a save. Found while writing tests for the lines of this file that no test reached.

### MS-FLUTTER-40. A sound test and a call that starts beside it overwrite each other

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/controllers/state_controller.dart` and `lib/screens/settings/sections/audio_settings.dart` |
| Status | Fixed in `8ec5435d` |

**Mechanism.** Sound Test asked for the microphone and then marked the app as being in a test, without looking at the call state again. End Test waited for `endCall` and then set the status to Inactive. The backend releases the call slot before that answer arrives, so a call can take it in between.

**Trigger.** Accepting a call while Android or iOS still asks for the microphone, or in the moment after End Test.

**Reproduction.** `gives way to a call that starts during the microphone prompt` and `that has ended leaves the call after it alone` in `audio_settings_test.dart`.

**Fix.** A test does not start beside a live call, only the test itself reports its end, and neither changes the status of a live call.

### MS-FLUTTER-41. A port written as a hexadecimal number is accepted

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/networking.dart` |
| Status | Fixed in `30962534` |

**Mechanism.** `int.tryParse` reads `0x50` as 80, for the listen port and in the check of the DNS endpoint.

**Trigger.** Typing `0x50` as a port.

**Reproduction.** The rows `0x50` and `localhost:0x35` in the tables of `networking_test.dart`.

**Fix.** Ports are parsed with radix 10.

### MS-FLUTTER-42. The color picker returns to its first color when its parent rebuilds

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/ui/components/tp_color_picker.dart` |
| Status | Fixed in `30962534` |

**Mechanism.** The picker compared the color its parent passes with the one it shows. A parent that does not follow the picker still passes the first one.

**Trigger.** A rebuild of the picker's dialog after a color was chosen. Only the Windows overlay section opens it.

**Reproduction.** `keeps the chosen color when its parent rebuilds with the old one` in `tp_color_picker_test.dart`.

**Fix.** The picker takes a color only when the parent passes a different one than before.

### MS-FLUTTER-43. A rate just below a unit has four digits

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/core/utils/format_utils.dart` |
| Status | Fixed in `30962534` |

**Mechanism.** The digits were counted before rounding, so 99,999 bytes per second read `100.0 KB`.

**Trigger.** A rate that rounds up to one more digit.

**Reproduction.** `a number that rounds up to one more digit still has three` in `format_utils_test.dart`.

**Fix.** The digits are counted after rounding.

### MS-FLUTTER-44. The log does not say which stored record failed or why

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/profiles_controller.dart` and `lib/core/utils/frontend_errors.dart` |
| Status | Fixed in `d22a828b` |

**Mechanism.** A `DartError` prints as `Instance of 'DartError'`. The warning about a stored room or contact named only its key, and uncaught backend errors reached the trace file the same way.

**Trigger.** A stored room with a member ID the backend cannot read, or any uncaught backend error.

**Reproduction.** The tests about damaged records in `profiles_controller_stored_data_test.dart` and `an uncaught backend error reaches the trace with its message` in `frontend_errors_test.dart`.

**Fix.** `errorText` gives the message of a backend error, and the warning names the record, its storage key and the reason.

### MS-FLUTTER-45. A call from a contact with a very long name cannot be answered

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/core/utils/dialog_utils.dart`, `acceptCallPrompt` |
| Status | Fixed in `33159dbe` |

**Mechanism.** The title of the prompt took as many lines as the name needed. A contact's name has no limit, and the title of a dialog does not scroll.

**Trigger.** A contact name of some hundred characters on a phone.

**Reproduction.** `a call from a contact with a very long name can be answered` in `dialog_utils_test.dart`. Before the fix Accept ended at y = 1670 on a screen 640 px high.

**Fix.** The title has at most three lines.

### MS-FLUTTER-46. The smallest overlay box cannot be dragged

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/overlay/overlay_position_widget.dart` |
| Status | Fixed in `3156421f` |

**Mechanism.** The corner that resizes the box is 20 px wide and covered a box of 10 px completely.

**Trigger.** Shrinking the overlay to its smallest size, on Windows.

**Reproduction.** `the box is drawn where the overlay is at its smallest` in `overlay_settings_test.dart`.

**Fix.** The corner leaves the top left half of a small box free.

### MS-FLUTTER-47. The name field of the create profile dialog is never disposed

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/profiles.dart` |
| Status | Fixed in `9e4a90ad` |

**Mechanism.** The page owned the text controller of a dialog that can outlive it, so it could not dispose it. A name typed into a dismissed dialog also came back in the next one.

**Trigger.** Dismissing the dialog with a name typed.

**Reproduction.** `the create dialog opens empty after one that was dismissed` in `profiles_test.dart`.

**Fix.** The dialog is a widget of its own that owns its field.

### MS-FLUTTER-48. A stored overlay value of the wrong type stops the app at startup

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/controllers/network_settings_controller.dart`, `loadOverlayConfig` |
| Status | Fixed in `52587aba` |

**Mechanism.** The fallback to the default overlay caught `DartError`, which preferences never throw. The failed cast left `init`, which `main` awaits before `runApp`.

**Trigger.** An overlay preference that was edited or written with another type.

**Reproduction.** `an unreadable stored overlay starts the app with the default one` in `test/core/network_settings_test.dart`.

**Fix.** Any error while reading the overlay means the default one.

### MS-FLUTTER-49. A noise suppression model that loads slowly replaces a later choice

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/core/utils/asset_loader.dart`, `updateDenoiseModel` |
| Status | Fixed in `bea76063` |

**Mechanism.** The model file was loaded and then handed over, whatever was chosen meanwhile.

**Trigger.** Choosing Hogwash and then Vanilla before the file has loaded.

**Reproduction.** `the model chosen last is used, however long an earlier one loads` in `asset_loader_test.dart`.

**Fix.** A model that is no longer the last choice is dropped.

### MS-FLUTTER-50. Hanging up plays the call-ended sound into the next call

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `contact_widget.dart`, `room_widget.dart` and `room_details_widget.dart` |
| Status | Fixed in `67e3f6a6` |

**Mechanism.** The three End buttons each held a copy of the race fixed as MS-FLUTTER-06 for calls the backend ends.

**Trigger.** Accepting a call right after hanging up, while the sound loads or starts.

**Reproduction.** `the end of a call is not heard over the call that follows` in `contacts_call_target_test.dart`, for all three buttons and both waits.

**Fix.** The buttons share `endCallOnScreen`, which checks for a live call after each wait.

### MS-FLUTTER-51. Settings rebuilds itself after it closed

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/view.dart`, `tapHandler` |
| Status | Fixed in `67e3f6a6` |

**Mechanism.** Choosing another section with unsaved network settings waits for a confirmation and then called `setState` without a `mounted` check.

**Trigger.** The settings page is removed while its confirmation is open.

**Reproduction.** `an answer that comes after Settings is gone changes nothing` in `settings_system_back_test.dart`.

**Fix.** The section changes only while the page is there. The page also disposes the controller of its log search.

### MS-FLUTTER-52. A file in the composer cannot be removed without a mouse

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/widgets/chat/selected_attachments.dart` |
| Status | Fixed in `2d2bd44b` and `53c043de` |

**Mechanism.** The button that removes a file was built only while a mouse hovered over it.

**Trigger.** Attaching a file on Android or iOS, or without a mouse on a desktop.

**Reproduction.** `a file can be removed where there is no mouse` and `the keyboard reaches the button of each file, which then shows` in `selected_attachments_test.dart`.

**Fix.** The button always shows on touch platforms. On a desktop Tab and a screen reader reach it while it is hidden, and it shows once it has the focus.

**After the merge.** `6a537695` on `master` rebuilt the row of files with a button that always shows. It took the place of this fix and of MS-FLUTTER-68. The tests in `selected_attachments_test.dart` now check a press on every platform, a screen reader and the keyboard.

### MS-FLUTTER-53. Contact names are sorted with capital letters first

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/widgets/contacts/sorted_contacts_list.dart` |
| Status | Fixed in `0edf8387` |

**Mechanism.** The names were compared by code unit, so lower case came after every capital.

**Trigger.** A contact named `ada` beside one named `Zoë`.

**Reproduction.** `capital letters make no difference to the order` in `sorted_contacts_list_test.dart`.

**Fix.** Names are compared in lower case.

### MS-FLUTTER-54. A stored accent with little opacity shows as an invalid color

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/general.dart` |
| Status | Fixed in `ab721a67` |

**Mechanism.** The field wrote the color as hex without its leading zeros, so `0x0a1e88e5` showed as `#a1e88e5`, which the form's own check refuses.

**Trigger.** Opening the general section after saving an accent whose opacity is below 16 of 255.

**Reproduction.** `the stored color is shown with all of its eight digits` in `general_test.dart`.

**Fix.** The field always shows eight digits.

### MS-FLUTTER-55. A codec, overlay or screenshare save that fails is an uncaught error

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/network_settings_controller.dart` |
| Status | Fixed in `7ce057be` |

**Mechanism.** The settings pages do not wait for these saves, and nothing caught their errors.

**Trigger.** Changing one of these settings on a full disk.

**Reproduction.** `codec, overlay and screenshare settings outlive a failed save` in `network_settings_controller_test.dart`.

**Fix.** The three saves log their failure, and the setting stays in use.

### MS-FLUTTER-56. Cmd+V attaches no image on a Mac

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/chat_input_controller.dart` |
| Status | Fixed in `69b195f1` |

**Mechanism.** The composer listened for Ctrl+V only. The field pastes text by itself, so only images were affected.

**Trigger.** Copying an image and pressing Cmd+V in the chat on macOS, or on iOS with a keyboard.

**Reproduction.** `can be Cmd+V on Apple platforms` in `chat_paste_race_test.dart`.

**Fix.** Cmd+V works on Apple platforms, and Ctrl+V still does. A browser keeps its own paste event.

### MS-FLUTTER-57. A damaged ringtone that cannot be removed keeps the app from starting

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/preferences_controller.dart`, `restoreCustomRingtone` |
| Status | Fixed in `ba27e145` |

**Mechanism.** A ringtone that cannot be restored is removed. That removal could fail too, and `main` waits for it before `runApp`.

**Trigger.** A damaged stored ringtone and a preference store that refuses the removal.

**Reproduction.** `the app starts when a damaged ringtone cannot be removed` in `preferences_controller_test.dart`.

**Fix.** The failed removal is logged. The user is still told that the ringtone is gone, and the next start tries again.

### MS-FLUTTER-58. Network settings opened during a save show the old values

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/screens/settings/sections/networking.dart` |
| Status | Fixed in `5b3875eb` |

**Mechanism.** The form read the settings when it opened. A save restarts the session manager and can take a while, so a form opened meanwhile kept the values from before the save. Its next save wrote them back.

**Trigger.** Pressing Save Changes, leaving the section and coming back before the save has ended.

**Reproduction.** `a page opened during a save waits for it and shows its result` in `networking_test.dart`, for a save that is taken and one that is refused.

**Fix.** The controller tells whether a change is under way. The form stays locked until it has ended and then shows the result.

### MS-FLUTTER-59. Screenshare options changed during the check are lost

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/screenshare_settings.dart` |
| Status | Fixed in `6404b3b2` |

**Mechanism.** The options stayed open while the button showed Verifying. A finished check drops the unsaved values, with those chosen since.

**Trigger.** Pressing Save and changing another option before the check has ended.

**Reproduction.** `locks the form until the backend has answered` in `screenshare_settings_test.dart`.

**Fix.** The options are locked during the check, as the network form already is.

### MS-FLUTTER-60. The path of the custom ringtone runs off the page

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/audio_settings.dart` |
| Status | Fixed in `c4a301e9` |

**Mechanism.** The path stood in a row with nothing to limit its width.

**Trigger.** A ringtone a few folders deep. On a phone, almost any path.

**Reproduction.** `a ringtone deep in the folders is shown with its whole path` in `custom_ringtone_test.dart`. Before the fix the row overflowed by 855 px.

**Fix.** The path takes the width that is left and wraps.

### MS-FLUTTER-61. A member with a long name cannot be taken out of a new room

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/widgets/contacts/add_entry_dialog.dart`, `_MemberChip` |
| Status | Fixed in `64785b8f` |

**Mechanism.** The chip took the full width of the name and pushed its remove button out of the dialog.

**Trigger.** Adding a contact with a very long name to a new room.

**Reproduction.** `a member with a very long name can be taken out of a room again` in `add_entry_dialog_test.dart`. Before the fix the chip overflowed by 1,014 px.

**Fix.** The name is cut where the chip ends.

### MS-FLUTTER-62. Many attached files push the message field off the screen

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/widgets/chat/chat_widget.dart` |
| Status | Fixed in `95b7822e` |

**Mechanism.** The files waiting to be sent took as much height as they needed. A message can carry 50.

**Trigger.** Attaching some dozens of files. The send button and the buttons that remove the last files were out of reach.

**Reproduction.** `a message with as many files as it can carry can be sent` in `chat_widget_test.dart`. Before the fix the panel overflowed by 432 px in a window 800 px high.

**Fix.** The files take at most a third of the panel and scroll.

**After the merge.** `6a537695` on `master` limits the files to three rows on a desktop and one on a touch screen, which took the place of this fix. The test stays.

### MS-FLUTTER-63. Screenshare options opened during a check show the old values

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/network_settings_controller.dart` and `lib/screens/settings/sections/screenshare_settings.dart` |
| Status | Fixed in `a4c1924e` |

**Mechanism.** The same as MS-FLUTTER-58. The page read the options when it opened, while the backend still checked the new ones. The next edit started from the old options and saved them again.

**Trigger.** Pressing Save, leaving the page and coming back before the check has ended.

**Reproduction.** `that still runs is waited for by a page opened meanwhile` in `screenshare_settings_test.dart`.

**Fix.** The controller checks and reads the options in one queue, so a read waits for the check before it.

### MS-FLUTTER-64. Closing the window loses settings that wait for the disk

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/app.dart`, `onWindowClose` |
| Status | Fixed in `ae77294d` |

**Mechanism.** Settings are written one at a time since MS-FLUTTER-30, and the window closed once the backend was down. A write that waited for its turn ended with the process. The saves of contacts, rooms and profiles waited in the same way.

**Trigger.** Changing a setting twice, or adding a room, and closing the window while the disk is slow.

**Reproduction.** The group `settings that are still being saved` in `app_window_test.dart`, for a volume, a switch, the accent, the codec and a room (KIMI-FLUTTER-04).

**Fix.** The first close waits for all of these queues, for three seconds at most. A second close still ends the app at once.

**On a Mac.** On macOS 27.3.1 two sliders were moved twice each and the window was closed within 5 ms. Both last values were in the preferences, and the process had ended. The same during a call saved the setting, and the peer heard an ordinary hang-up 0.1 s after the close.

### MS-FLUTTER-65. A failed read replaces the stored overlay by the default one

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/controllers/network_settings_controller.dart`, `loadOverlayConfig` |
| Status | Fixed in `d1c38f07` |

**Mechanism.** The fallback of MS-FLUTTER-48 took every error for a damaged value. After a read that failed once, the default overlay was in use, and the overlay page stored it when it closed.

**Trigger.** A preference store that is busy during the start.

**Reproduction.** `an overlay the store cannot read right now is not taken for damaged` in `test/core/network_settings_test.dart` (KIMI-FLUTTER-06).

**Fix.** Only a value of the wrong type means the default overlay. A failed read ends the start, as it does for every other setting.

### MS-FLUTTER-66. A failed read deletes the custom ringtone

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/controllers/preferences_controller.dart`, `_restoreCustomRingtone` |
| Status | Fixed in `fbe506cc` |

**Mechanism.** The same mistake as MS-FLUTTER-65, found while looking for others. Every error at the start removed the setting and the stored file, also one from the file system.

**Trigger.** Another program that holds the ringtone file during the start.

**Reproduction.** `a stored ringtone that cannot be read right now is kept` in `preferences_controller_test.dart`.

**Fix.** Only a ringtone the backend refuses is removed. After any other error the app starts without it and tries again next time.

### MS-FLUTTER-67. Two noise suppression models can be taken over in either order

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/core/utils/asset_loader.dart`, `updateDenoiseModel` |
| Status | Fixed in `1ab6a0bd` |

**Mechanism.** MS-FLUTTER-49 dropped a model that loaded late. Once loaded, two models could still be with the backend at the same time, which parses a model before it takes it over.

**Trigger.** Choosing Hogwash and then Vanilla while the backend parses the first.

**Reproduction.** `the model chosen last is used, however long the backend takes one over` in `asset_loader_test.dart` (KIMI-FLUTTER-07).

**Fix.** The backend gets one model at a time, and only the one chosen last.

### MS-FLUTTER-68. A click on a hidden button removes a file from the composer

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/widgets/chat/selected_attachments.dart` |
| Status | Fixed in `54a0b660` |

**Mechanism.** MS-FLUTTER-52 keeps the button in place while it is hidden, for the keyboard and screen readers. It took clicks too.

**Trigger.** Tapping the corner of a file on a desktop with a touch screen, which sends no hover first.

**Reproduction.** `a tap on a file whose button is hidden only shows the button` in `selected_attachments_test.dart` (KIMI-FLUTTER-05).

**Fix.** A cover without semantics takes the first tap and shows the button. The keyboard and a screen reader still reach the hidden button, which `a screen reader removes a file whose button is hidden` checks.

### MS-FLUTTER-69. An overlay that was moved is lost when the app closes

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/overlay/overlay_position_widget.dart` |
| Status | Fixed in `4e45ba6d` |

**Mechanism.** The place and size of the overlay were stored only when the section closed. Closing the window does not close the section.

**Trigger.** Dragging the overlay box and closing the app from there, on Windows.

**Reproduction.** The two dragging tests in `overlay_settings_test.dart`, which now look at the store after a drag.

**Fix.** The end of a drag stores the overlay.

### MS-FLUTTER-70. A phone loses settings that wait for the disk

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/app.dart` and `lib/core/utils/turn_queue.dart` |
| Status | Fixed in `be83a563`, simplified in `ed8f37eb` |

**Mechanism.** Since MS-FLUTTER-30 a setting is written only after the write before it. MS-FLUTTER-64 waits for the queue when a window closes. A phone ends the app without asking, so a change behind a slow write was never handed over. Before the campaign every write reached the store at once.

**Trigger.** Changing a setting twice on Android or iOS while a write is slow, and leaving the app.

**Reproduction.** `go out when a phone app becomes …` in `app_window_test.dart`, for inactive, hidden, paused and detached, `go out again for a change made while the app is left`, and the tests for contacts and rooms beside them (GLM-FLUTTER-13). `turn_queue_test.dart` covers the queue.

**In the iOS Simulator**, iOS 27.3 on 2026-12-29, a contact's name and volume and three audio settings were changed, and the app was ended at once with `simctl terminate`. In every other round another app came to the front first. All values were back after the start in 14 of 14 rounds. The code from before the fix was not run there. An iPhone or an Android phone was not used for this.

**On an Android emulator.** Measured on 2026-12-29 on an emulator with Android 16. No phone was used. One round changes three sliders, a contact's name, a room's name, a switch and the accent color within about four seconds, presses the home button right after the last change and ends the process. The app is started again and its screens are compared with what was set.

| Rounds | End of the process | Lost |
|---|---|---|
| 24, debug build | `am kill` and `am force-stop` in turn, sent 0.06 to 0.91 s after the home button | none |
| 24, release build | the same, 0.10 to 0.92 s | none |
| 12, release build, no added wait | the same, 0.08 to 0.36 s | one, a room's name saved right before the home button, with `am force-stop` 0.19 s after it |
| 12, release build, 18 slider values on three keys in 0.4 s | the same, 0.16 to 0.63 s | none, the last value of each key was kept |
| 8, debug build, without the home button | `am force-stop` 0.09 to 0.22 s after the last change | two of the three rounds whose last change was a room's name |

`am kill` only ends a process that is behind another app, which took 1.3 to 2.3 s after the home button, and none of the 30 rounds with it in the first three rows lost anything. A room's name needs about 0.2 s to reach the disk, with or without the home button, so a process that is ended sooner than that loses it. Typing the color writes its key three times in a row, and the last value was the stored one in every round.

**Fix.** When the app leaves the front, every waiting write goes to the store at once, in its order, and later ones wait until it has finished. Each write runs once. Contacts and rooms are included, except in a browser and while a change to the profiles is under way. The desktop is left out, because its stores write one shared file, and two writes at once can damage it.

**Why the design changed.** The first version ran an early write a second time in its turn, in case an older write ended after it. That second run was itself not safe. KIMI-FLUTTER-09 showed an early write that ended after everything else and replaced a newer value. `a9ede0a0` answered with a wait of up to five seconds and a list of writes to repeat, and GLM-LATE-01 found an order in which the repeat put the older value back. GLM-LATE-02 found that the repeats could double with each late write.

All of this guarded against a store that finishes writes in another order than it got them. The stores of a phone do not do that, by the source of the versions in `pubspec.lock`.

| Store | Version | Why the order holds |
| --- | --- | --- |
| Settings on Android | `shared_preferences_android` 2.5.5 with DataStore 1.2.1 | The call from Dart enters the plugin without a wait. The plugin hands it to a dispatcher that runs one task at a time, first in, first out, and that task puts the write into the serial queue of DataStore. |
| Settings on iOS | `shared_preferences_foundation` 2.6.2 | The value is set before the call returns. |
| Contacts and rooms on Android | `flutter_secure_storage` 11.2.0 | One worker thread runs all calls. |
| Contacts and rooms on iOS | `flutter_secure_storage_darwin` 0.4.3 | One serial queue runs all calls. |
| Settings in a browser | `shared_preferences_web` 2.4.3 | The value is set during the call. |
| Contacts and rooms in a browser | `flutter_secure_storage_web` 2.1.1 | **It does not hold.** Each value is encrypted first, which takes a while of its own. These writes wait for their turn there. `a browser gets the contacts and rooms one write at a time` in `general_web_test.dart` checks it. |

Version 2.4.23 of the Android plugin kept the order by other means, a background thread that blocked until each write was done, so the mechanism does change between versions. An update of these plugins has to be checked for this again.

The order holds for writes, and not for operations that make several of them with waits between. Choosing a microphone wrote its ID and then its name, and a new name that started early could end up below the older one. `ed8f37eb` therefore gives every write of the audio, codec and overlay settings a turn of its own. The test is `a new device name that starts early is not replaced by the older one` in `audio_settings_controller_test.dart`. A write that never ends holds up the ones after it, as it did before MS-FLUTTER-70, but no longer keeps them from going out when the app is left.

### MS-FLUTTER-71. A ringtone that can never be read is not reported

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/preferences_controller.dart` and `lib/app.dart` |
| Status | Fixed in `71f56f93` |

**Mechanism.** MS-FLUTTER-66 keeps a ringtone that storage does not hand over. If that never changes, for example because of the permissions of the file, only the log said so.

**Trigger.** A stored ringtone the app is not allowed to read.

**Reproduction.** `a stored ringtone that cannot be read right now is kept` in `preferences_controller_test.dart` and `a ringtone that could not be read is reported as kept` in `app_window_test.dart` (GLM-FLUTTER-11).

**Fix.** The start shows a dialog that says the default ringtone is in use, and that the next start tries again.

### MS-FLUTTER-72. A noise suppression model that fails stays selected

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/audio_settings_controller.dart` and `lib/screens/settings/sections/audio_settings.dart` |
| Status | Fixed in `ebb25e91` and `37a660bf` |

**Mechanism.** The model was stored and shown before it was loaded, and nothing waited for the result. When it could not be loaded or the backend refused it, the page named a model that was not in use.

**Trigger.** A damaged model file.

**Reproduction.** The group `a noise suppression model that cannot be used` in `audio_settings_test.dart`, `denoise_model_test.dart`, and `a start with a model the backend refuses shows the built-in one` in `main_test.dart` (GLM-FLUTTER-12).

**Fix.** The page goes back to the model in use, or to Off, and shows the error. At startup the stored choice is kept for the next start, the page names the built-in model, and a dialog says so.

**Correction (KIMI-FLUTTER-11).** `ebb25e91` went back at once, while an earlier model could still be on its way to the backend. With Hogwash in use, a switch to Vanilla under way and a second choice of Hogwash that could not be loaded, Hogwash stayed selected and stored although Vanilla was then in use. Since `37a660bf` the way back waits for the earlier changes and is taken only while the failed choice is the latest. The tests are `a failed choice makes room for a change that was still under way` and `a failed choice leaves one alone that was made after it` in `denoise_model_test.dart`.

### MS-FLUTTER-73. A stored number outside its range shows as another value than the one in use

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/audio_settings_controller.dart` and `lib/controllers/network_settings_controller.dart` |
| Status | Fixed in `a64e22c4` and `1491eff2` |

**Mechanism.** A slider stops at its end, while the backend was given the stored number. A stored volume of 100 dB showed as 15 and was used as 100. Codec bits that are not a number showed as 8.0, and the core used 2.0. An overlay place that is not finite ended the start, because `main` rounds it.

**Trigger.** A value written by another program. The app itself stores only what its sliders give.

**Reproduction.** `stored numbers no slider can reach are brought within its limits` in `audio_settings_controller_test.dart`, `stored bits that no peer accepts become the ones the core would use` and `stored overlay numbers that cannot be drawn become the default ones` in `network_settings_controller_test.dart`, and `stored codec bits show as what the backend receives` in `audio_settings_test.dart`. The codec case came from the review of the audio area.

**Fix.** The numbers are brought within the limits when they are loaded, and the sliders use the same limits. The listen port, the volume of a contact and the screenshare options already agreed.

**Correction (KIMI-FLUTTER-10).** `a64e22c4` left a finite overlay width or height of zero or less in place, and `main` gave it to the overlay window while the preview showed a box. Since `1491eff2` a size below one pixel becomes the default one. A negative place stays, because a screen can lie left of or above the main one. The cases are in `stored overlay numbers that cannot be drawn become the default ones`.

### MS-FLUTTER-74. A block waits behind an earlier save

| | |
| --- | --- |
| Kind | security |
| Severity | medium |
| Location | `blockPeer` and `unblockPeer` in `lib/controllers/profiles_controller.dart` |
| Status | Fixed in `87e9cd88` |

Found by a review on 2026-12-28, after `master` had been merged. The block list came with `2728c7c4` and was not part of the code this campaign started from.

**Mechanism.** `blockPeer` told the backend in the queue that also holds every save of contacts, rooms and profiles. A save that did not end, for example because the system asks to unlock the keyring, kept the block from starting. The menu had shown the peer as blocked by then, while the backend still admitted it and left a running call or room connected. A phone app that was left at that moment lost the block, because an operation with several writes cannot start early.

**Trigger.** A slow or stuck save of a contact or room, and then a block.

**Reproduction.** `a slow save delays neither a block nor its way to the store` and `a block ahead of a waiting profile switch is for the first profile` in `profiles_controller_test.dart`. Both failed on the old code, where the backend had heard of no block.

**Fix.** Changes to whom the backend admits have a queue of their own. A profile switch takes a turn there too, because it replaces the backend's block list, so a block still belongs to the profile it was made in. The block list and the contacts are saved as single writes, the block list first.

**Review.** GLM accepted the fix and made seven mutants of it. Two survived, an unblock that reaches the next profile and a block that is reported before the backend has ended the call. `c9014398` adds a test for each.

### MS-FLUTTER-75. The first call on a Mac waits for the microphone prompt

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `requireMicrophonePermission` in `lib/core/utils/microphone_permission.dart` |
| Status | Fixed in `e59d70e6` |

Found on 2026-12-29 in the first call of the app on macOS 27.3.1.

**Mechanism.** The app asked for the microphone before a call only on phones. On macOS the system asks when the backend opens the microphone, and that call into CoreAudio returns when the user has answered. The backend opens it after the other side has accepted, on the task that also hears a hang-up.

**Trigger.** The first call after the app was installed. Also every call after a refusal, which macOS answers with a microphone that delivers silence.

**Reproduction.** Ada accepted at 09:01:08, and the app showed "Connecting" until 09:02:21, when the prompt was gone. A sample of the process in between had the task in `AudioUnitSetProperty`, below `cpal` and `setup_input`. Until then the peer was in a call with nobody. When the microphone had been refused, two later calls ran without a word to the user. MS-AUDIO-20 has the hang-up. The tests of the prompt on phones now also run for macOS, and eight of them failed there before the fix.

**Fix.** `MainFlutterWindow` asks with `AVCaptureDevice.requestAccess` before a call is started or accepted, a room is joined or an audio test runs. With the refusal in place, the app then showed "Telepathy needs the microphone for calls. Allow it in the system settings and try again." and called nobody.

### MS-FLUTTER-76. A received location file starts a program without a warning

| | |
| --- | --- |
| Kind | security |
| Severity | medium |
| Location | `_runnableExtensions` in `lib/core/utils/file_name.dart` |
| Status | Fixed in `00f3e4ef` |

**Mechanism.** The app warns before it opens a received file that can run code. macOS has seven types of small files that only name a place, and opening one opens that place. The list had `.webloc` and none of the others.

**Trigger.** A peer sends `Fotos.fileloc`, a text of 258 bytes with the address of a program. The user saves it and clicks "Open". The address can also be on a network share.

**Reproduction.** On macOS 27.3.1 a received `.fileloc` with the address of the Calculator started it with that one click. macOS refused `.inetloc` and `.ftploc` with the same content. `programs, scripts, installers and web pages can run code` in `file_name_test.dart` failed for the new names.

**Fix.** All seven types that `CoreTypes.bundle` declares are on the list, and Excel's binary format with macros, `.xlsb`, which was missing too. The app now shows "Open this file?" for the same file, and the Calculator stays closed.

**Review.** Kimi found that the add-ins of Office were missing, which Word, Excel and PowerPoint load as code. They are on the list since `0068d9f3`. The older document formats such as `.doc` and `.xls` can carry macros too and are not on it, because the app would then warn about every ordinary document of that kind. Office itself asks before it runs a macro.

### MS-FLUTTER-77. Received files are not marked as downloaded on a Mac

| | |
| --- | --- |
| Kind | security |
| Severity | medium |
| Location | `macos/Runner/Info.plist` |
| Status | Fixed in `24e457de` |

**Mechanism.** Gatekeeper checks a program from elsewhere if the app that saved it set `com.apple.quarantine`. Only a sandboxed app gets this for free. The released app is not signed, so its entitlements and its sandbox have no effect, and it set no mark.

**Trigger.** A peer sends a program, or an archive with one, and the user opens it in Finder. There the app's own warning does not apply.

**Reproduction.** `xattr -l` was empty for the files that the app had saved. No test covers it, because only macOS reads the key.

**Fix.** `LSFileQuarantineEnabled` in `Info.plist`. The next file had `com.apple.quarantine: 0081;6b337c7f;Telepathy;`.

### MS-FLUTTER-78. A received file can hide from the list of saved files

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `sanitizeFileName` in `lib/core/utils/file_name.dart` |
| Status | Fixed in `09c7e4f6` |

**Mechanism.** The list leaves out `.DS_Store`, `desktop.ini` and `Thumbs.db`, which Finder and Explorer put into a folder. A peer could give a file one of these names.

**Trigger.** Saving such a file. The chat says "Saved", the list does not show it, and "Delete All" leaves it. Explorer reads a `desktop.ini`.

**Reproduction.** After "Delete All" a second `.DS_Store` was saved as `.DS_Store (1)`. `a file cannot pose as one the system keeps in a folder` failed.

**Fix.** Such a file gets an underscore in front, as the device names of Windows do. The list and the new name use one rule, which ignores upper and lower case.

### MS-FLUTTER-79. A phone app that returns to the front shows every contact offline

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `didChangeAppLifecycleState` in `lib/app.dart` |
| Status | Fixed in `a31c05ba` for the return to the front. Open for a network that comes back while the app is in front |

Found on an Android 16 emulator on 2026-12-29. No phone was used.

**Mechanism.** Android blocks the network of an app that is behind another one ([MS-TOOLING-55](tooling.md#ms-tooling-55-a-call-ends-about-40-seconds-after-the-app-leaves-the-front)). The sessions end, and nothing dials them again. Each contact shows its retry button until the user presses it or the contact dials.

**Trigger.** The app behind another one for more than about 40 seconds.

**Reproduction.** With two contacts connected, the home button and 90 seconds. The peer saw its session end after 39 s. Four minutes after the return both contacts were still offline.

**Fix.** A phone app that resumes dials every contact whose session is inactive, also one that was offline before, which may be there by now. The core joins a dial to one that is under way. On the emulator both peers were connected again 1.6 s after the return, with no tap.

**Test.** `a phone app that returns to the front dials the contacts that are offline` in `app_window_test.dart`.

**Left open.** The same happens when the network is away for more than about 30 seconds while the app is in front. With Wi-Fi and mobile data off for 85 seconds, and with airplane mode, the contacts were still offline 60 seconds after the network was back. The frontend gets no signal for that. A fix needs one from the core or a connectivity plugin.

### MS-FLUTTER-80. Twice the text size cuts button labels and overflows the audio settings

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/ui/components/tp_button.dart` and `lib/screens/settings/sections/audio_settings.dart` |
| Status | Fixed in `75d618a0` |

Found on an Android 16 emulator on 2026-12-29, with the font scale of the system at 2.0 in portrait. No phone was used.

**Mechanism.** A `TpButton` with a width and a height put its label into a box of exactly that size. A label that large text wraps was cut below its first line. "Revert primary color to default" read "Revert primary", "Check for updates" read "Check for", and Sound Test and the Active mark of a profile were cut the same way. In the audio settings four rows put a label and a control side by side without a limit, and overflowed by 97, 8.1, 6.0 and 5.0 px.

**Fix.** The label box keeps its width and grows taller. The labels of the audio rows wrap, and the path of the custom ringtone moves below its button where it does not fit beside it. `a ringtone deep in the folders is shown with its whole path` allowed the path only beside the button and now allows both places.

**Tests.** `a fixed label box grows for a label that large text wraps` in `tp_controls_test.dart` and `fits a phone at twice the text size` in `audio_settings_test.dart`. Both failed before the fix. On the emulator the audio settings show no overflow at twice the text size after it. The other 13 screens showed none in portrait before it, at either size.

### MS-FLUTTER-81. A phone in landscape hides the sliders and the forms

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/home/home_page.dart`, `lib/ui/components/tp_dialog.dart` and `lib/screens/settings/menu.dart` |
| Status | Fixed in `e89f29e6` and `8a72952f` |

Found on an Android 16 emulator on 2026-12-29, 914 by 411 dp in landscape. No phone was used.

**What was seen.** The wide layout gives the contacts 225 dp of height. The call controls keep their status line and their button bar, and the three sliders are left a strip of 7 dp to scroll in. With the keyboard open the Add Contact dialog has room for its title alone, and a debug build reports "BOTTOM OVERFLOWED BY 22 PIXELS" for the dialog and by 103 pixels for the page behind it. The fields cannot be seen while typing.

The settings were looked at later, in widget tests at the size of three phones. Their menu overflowed by 25 px at 915 by 411 and by 76 px at 640 by 360, where "View Log" could not be reached.

**Fix.** A window that is at least 520 px wide and lower than 600 px shows the contacts, or the room, beside the call and chat tabs. All three sliders fit without scrolling down to 640 by 360, and two of them at 533 by 320, and the list shows as many rows as fit. While the user types in the chat, the tabs and most of the margin give way to the last message and the text field. A dialog in a window lower than 480 px scrolls as a whole, title and buttons included, and follows the keyboard at once, so that the focused field scrolls into view. The keyboard of a dialog no longer moves the page behind it. The settings menu scrolls. The layout is chosen by the size of the window without the keyboard, or it would change under the text field. Turning the phone keeps the open tab and what a dialog holds.

At twice the text size the time of a call was cut off, the "Session Manager" chip cut its text, and the connection of a contact and the header of the contacts overflowed in a narrow column. These are fixed too. The third slider needs a scroll then.

**Tests.** `landscape_layout_test.dart` for three phones and a low desktop window, `in a window as low as a phone in landscape` in `tp_dialog_test.dart` and `every section can be reached on a phone in landscape` in `view_test.dart`. 16 of them failed before the fix.

**Review.** GLM found that a wide window between 540 and 595 px high overflowed under the keyboard of the chat, before the fix and after it. The limit was 540 px and is 600 px now. Three mutants of the fix survived, and a test catches each since `8a72952f`.

**In the iOS Simulator**, on 2026-12-30 with iOS 27.3 and the notch on either side, the home page, the chat, Add Contact and the settings fit, and turning the phone kept the call, the tab and the draft. Two faults were left. The keyboard of the chat could only be closed by sending the draft, because an iPhone's keyboard has no key for it and the layout hides the tabs. A tap beside the field and a drag over the messages close it since `5bc0a807`. The panel of a room was not as tall as the one beside it.

### MS-FLUTTER-82. A stored network setting of another type keeps the app from starting

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `lib/controllers/network_settings_controller.dart`, `loadNetworkSettings` |
| Status | Fixed in `c8e2d3d2` |

Found on 2026-12-30, when the settings that #220 reads at the start were damaged on purpose.

**Mechanism.** `loadNetworkSettings` cast each stored value to its type. A value of another type failed the cast, the error left `init`, and the app showed "Could not start Telepathy. Please reopen the app." at every start. Seven keys did this. One of them is `customDnsEnabled`, which no version uses any more and which #220 reads only to say that the DNS server is gone.

**Trigger.** A network preference that was edited or written with another type.

**Reproduction.** `a stored value of another type counts as not stored` in `network_settings_controller_test.dart` and `stored network values of another type start the app with the defaults` in `test/core/network_settings_test.dart`.

**Fix.** A value of another type counts as not stored, so its default is used. A store that does not answer still ends the start, as MS-FLUTTER-73 decided for the overlay. `a store that does not answer ends the start` holds that.

**Limit.** The stores of Linux, Windows and the tests report another type as a `TypeError`. Android's store raises its error on the Kotlin side, which reaches Dart as a `PlatformException` like any failed read, so the start still ends there. That was read from the plugin and not run.

### MS-FLUTTER-83. The switches of the custom servers overflow a narrow phone at twice the text size

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/screens/settings/sections/networking.dart` |
| Status | Fixed in `a1b3469e` |

**Mechanism.** The rows "Use Custom Relays" and "Use Custom Pkarr Relay" put a label and a switch side by side without a limit. In a window 411 px wide at twice the text size the second one overflowed by 3.8 px.

**Reproduction.** `the notice and the form fit a phone of 411 by 915 at text size 2.0` in `test/screens/network_notice_test.dart`. The same test passes for 915 by 411 and 640 by 360, at both text sizes, before and after the fix.

**Fix.** The label takes the room that the switch leaves and wraps.

### MS-FLUTTER-84. The network notice does not say which servers are in use meanwhile

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/app.dart`, `_warnAboutNetworkSettings` |
| Status | Fixed in `630a7f7f` |

Found by GLM in its review of #220 (GLM-220-04).

**Mechanism.** After an upgrade the app no longer uses a custom DNS server, and it skips servers that need HTTPS. From the first second it looks contacts up through n0's default servers. The notice said that the DNS server is gone and that defaults are used "where no valid address remains". It did not say that this has already happened, or that contacts known only to the user's own servers may be offline.

**Fix.** The part about the DNS server reads "It already looks up contacts through n0's default Pkarr relay instead, so contacts that only your DNS server knew may be offline." It names "your Pkarr relay" when the user has one that is still in use, and it adds where to enter one when no other part of the notice does. The part about skipped servers reads "It already uses n0's default servers where no valid address remains, so contacts on your own servers may be offline."

**Tests.** `the notice says which servers are in use meanwhile` in `network_notice_test.dart`, for the three cases.

**Left to the owner.** GLM also suggests that the app looks nobody up until the user has chosen, when the DNS server was the only way to find contacts. That changes what #220 decided and is not done here. `PRIVACY.md` is unchanged.

### MS-FLUTTER-85. The sounds of Deafen and Undeafen are swapped

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `assets/sounds/deafen.sea`, `undeafen.sea` |
| Status | Fixed in `a505389b` |

Reported by the owner, and the same in v2.11.0. The code asked for the right file. The files hold spoken words, and speech recognition read `deafen.sea` as "Undeafened" and `undeafen.sea` as "Deafened". They have been that way since they were added in `0e1b6a53`. The files changed places.

### MS-FLUTTER-86. On the web a sound waits for the server at every press

| | |
| --- | --- |
| Kind | bug |
| Severity | medium |
| Location | `web/startup.js`, `lib/core/files/asset_loader.dart` |
| Status | Fixed in `985e2537` |

Reported by the owner on the preview of this branch.

**Mechanism.** A press made three requests in a row. One was for the sound, and each of the two workers that a sound starts loaded `telepathy_core.js`. `pages.dev` lets a browser use none of them without asking. On `app.telepathy.nexus` the script may be kept for four hours, so the delay was not heard there. v2.11.0 on `pages.dev` was as slow as this branch.

| Network delay added | `app.telepathy.nexus` | Preview, and v2.11.0 on `pages.dev` | After the fix |
| --- | --- | --- | --- |
| None | 184 ms | 179 and 183 ms | 150 ms |
| 100 ms | 229 ms | 403 and 409 ms | 152 ms |

Each is the median of 20 presses in Chromium, from the press to the first sound in an audio buffer.

**Fix.** The sounds stay in memory once they are loaded, and the short ones are loaded at the start. The page loads the script once and gives it an address of its own, from which every worker loads it.

**Tests.** `test_a_sound_plays_without_a_request` in the browser, and `a sound is loaded once, and again after a load that failed`.

## Weak and missing tests

| ID | Kind | What was open | Tests | Commit |
| --- | --- | --- | --- | --- |
| MS-FLUTTER-15 | missing test | The accent setting, the layout breakpoints and the choice of denoise model had no test. | `interface_controller_test.dart`, `layout_context_test.dart`, `asset_loader_test.dart` | `66197823` |
| MS-FLUTTER-16 | weak test | The helper tests checked one happy path each. Room details, the update check, the console, long file extensions and the restore of error handlers were open at their boundaries. | `test/core/utils/` | `8df0f07d` |
| MS-FLUTTER-17 | weak test | Nothing closed the incoming-call prompt from outside, rang without a navigator, or checked that the ringtone stops. | `dialog_utils_test.dart`, `core_event_handler_test.dart` | `80fec069` |
| MS-FLUTTER-23 | weak test | No test read an audio setting, the codec range or the overlay settings back after a restart. The chat controller's send claim, generation and attachment results were only reached through widgets. | `audio_settings_controller_test.dart`, `network_settings_controller_test.dart`, `chat_controller_test.dart` | `939dc2cb`, `b635ac2a` |
| MS-FLUTTER-24 | weak test | Ctrl+V was pressed once in a focused composer. Listening without focus, after disposal, twice, or to other keys survived. | `chat_paste_race_test.dart` | `54e59742` |
| MS-FLUTTER-25 | missing test | `runOutgoingCallStartLifecycle` had no test of its own. Its sound handle, its late-sound paths and its refusal report survived. | `call_start_lifecycle_test.dart` | `0f9d26be` |
| MS-FLUTTER-26 | weak test | The call state tests follow the lifecycle. Dropped notifications, leftovers after a call and a start request settling twice survived. | `state_controller_announces_test.dart` | `2194ca1d, 1c24d972` |
| MS-FLUTTER-27 | missing test | No test opened a profile named on the command line or loaded a damaged contact or room record. | `profiles_controller_stored_data_test.dart` | `a24c9de2`, `6f32cfa4` |
| MS-FLUTTER-28 | weak test | A renamed room and a changed contact volume were checked in memory only. No call button was pressed during an audio test or right after a call. | `contact_room_dialogs_test.dart` | `f084b9af` |
| MS-FLUTTER-29 | missing test | The chat was never given oversized or hostile text and file names. | `chat_hostile_content_test.dart` | `8f425ce1` |
| MS-FLUTTER-31 | missing test | Nothing built the room panel with a real room or read the call details. The chips, the "n/m online" count, the 240 px chart threshold, the latency and bandwidth tiles and the call header could all be changed. | `call_panels_test.dart`, `call_controls_test.dart` | `a02655c5` |
| MS-FLUTTER-32 | missing test | The messages with which the add dialog refuses an entry had no test, and neither had pasting a peer ID or adding a contact with Enter. `SnapScrollPhysics` was only constructed. | `add_entry_dialog_test.dart`, `snap_scroll_physics_test.dart` | `3569e10e` |
| MS-FLUTTER-33 | missing test | The tests of the network form only reached the refusals of the backend. Every check the form makes itself, for the listen port, the bind addresses, the relay URLs, the DNS endpoint, the DNS origin domain and the pkarr relay, could be removed or moved by one. | `networking_test.dart` | `647beb94` |
| MS-FLUTTER-34 | weak test | No test picked an overlay color. The drags went so far past an edge that the checks for the right and bottom sides passed with their sums turned into differences. Nothing closed the section, looked at the box at its smallest size or reported a screen with a zero side. | `overlay_settings_test.dart` | `ed54d26a` |
| MS-FLUTTER-36 | missing test | The End Test branch of the audio section, the 100 ms guard against a double click, the choice of the Hogwash model and the custom ringtone switch had no test. | `audio_settings_test.dart` | `639ed844` |
| MS-FLUTTER-37 | missing test | No test sent a window event to the app. The shutdown before the window closes, the forced close on a second click, the statistics pause while minimized and the update check at startup could be removed. | `app_window_test.dart` | `80df4340`, `151fdab9` |
| MS-FLUTTER-38 | missing test | A message the backend refuses, a clipboard that refuses room details, and a manual update check that finds a newer release or none had no test. | `chat_send_race_test.dart`, `contact_room_dialogs_test.dart`, `general_test.dart` | `9ca861c9` |
| MS-FLUTTER-39 | weak test | The settings page was never resized across its breakpoint, the home page was not tested at the breakpoint itself, a duplicate profile name was only tried in lower case, and the screenshare options were only saved after a change of framerate. | `view_test.dart`, `home_page_layout_test.dart`, `profiles_test.dart`, `screenshare_settings_test.dart` | `c0433f3e` |

**Tests written for the survivors of the second pass.** They closed gaps in tests and have no ID of their own.

| Area | What could change unnoticed | Commits |
| --- | --- | --- |
| Profiles | The order of the writes of a new or deleted profile. The power is now cut between any two of them. | `fb89436f` |
| Startup | The stored ringtone, screenshare options and sensitivity on their way to the backend | `e83e30c9`, `bf43d936` |
| Settings | Late failures, cleared errors, the overlay entry, VBR effort Off, a second visit to the network page during a save, and the noise suppression model that works | `c6862c95`, `a2923cea`, `cb347817`, `d5f03e33` |
| Leaving the app | Network, screenshare and ringtone changes when a window closes, and every change to contacts and rooms on a phone | `3d216300`, `9ba111b4`, `872a9d45` |
| Calls | The ringing after an answer and after hanging up, the call-ended sound, the reason for each ended screen share, the Stop icon | `9a5156a6`, `2298e0e5`, `60d5c8d3` |
| Chat | The keys and platforms of a paste, a message of files alone, the buttons of a disabled chat | `7f94a6cf`, `60d5c8d3` |
| Contacts | The focus of the add dialog, refusals that no longer hold, the Restart button, an added contact that shows at once | `3b2a03ac`, `2298e0e5`, `d1fd60c7`, `52ca4474` |
| Design system | The painted controls, checked by their pixels, and the keys, menus, labels, tooltips, toasts and color picker | `68980e54`, `9db8b409`, `c1be3fa1`, `887441dc`, `eb09d7f6`, `60d5c8d3`, `a0de0f96` |

## Stress runs

All runs used `flutter test` on Linux with the debug `telepathy_core` library. The machine was shared. It ran at a load of 50 to 60 on 20 cores for the first part and of about 20 to 35 later, which slows timers and file I/O and is itself part of the stress.

| Run | Command or test | Result |
| --- | --- | --- |
| Baseline | `flutter test --coverage --concurrency=6` at `a485f97b` | 611 passed, 2 skipped, 4 min 36 s. Line coverage 6,112 of 6,788 (90.0%). |
| Hostile and oversized chat content | `test/widgets/chat/chat_hostile_content_test.dart` puts long unbroken text, bidirectional overrides, stacked combining marks, whitespace-only text and file names with an override that hides an extension through the chat at 400 px and 1280 px. | 4 tests pass. No overflow and no exception, and a saved file name carries no override. No finding. |
| Drafts in one millisecond | `chat_controller_test.dart` attaches 30 files of one name inside one clock tick. | Failed before MS-FLUTTER-10 with shared names, passes after. |
| Loss window | `statistics_controller_test.dart` feeds 250 samples with a spike that leaves the window. | Failed before MS-FLUTTER-01, passes after. |
| Writes held by the store | `test/support/parked_preferences.dart` holds every write until the test lets it through. The controller tests check that one write is out at a time and that a change is done once it is on the disk. | Failed before MS-FLUTTER-30 for four controllers, passes after. |
| Held steps | Every race reproduction holds the awaited step with a `Completer` and makes the change before it releases the step. Sound assets, playback start, the clipboard, `listDevices`, the overlay switch, the screenshare check, the send of a message and the restart of the session manager were held this way. | The reproductions among them failed before their fix and pass after. |
| Repeats | `flutter test --concurrency=4` on the 13 test files whose result depends on an order or on time, ten rounds in a row at a load of 52 to 61. They are the tests of the four controllers with a write queue, `turn_queue_test.dart`, `core_event_handler_test.dart`, `chat_controller_test.dart`, `statistics_controller_test.dart`, `chat_hostile_content_test.dart`, `app_window_test.dart`, `screenshare_settings_test.dart`, `call_controls_test.dart` and `call_start_lifecycle_test.dart`. | 10 of 10 rounds passed, 141 to 144 tests each, 33 to 50 s per round. |
| Full suite | `flutter test --coverage --concurrency=6 test` at `6f32cfa4` | 830 passed, 2 skipped, 93 s. `dart format .` changed nothing and `flutter analyze --fatal-infos --fatal-warnings` found no issues. |
| Power cut | `profiles_controller_power_cut_test.dart` creates and deletes profiles, saves rooms and contacts, and cuts the power after every possible number of writes, then starts again. | Every restart finds complete profiles and one that is active. No finding. |
| Early writes on a phone | A scratch run ended three writes, two of them started early, in every possible order. | It found the older value on top (KIMI-FLUTTER-09). It was dropped with the change of design, because no store of a phone ends writes in another order than it got them. |
| Real app | The Linux debug build of `ed8f37eb` on a virtual display and loopback only. The store held a volume of 100 dB and a sensitivity of -30. | Both showed at the end of their slider. A sensitivity changed in the moment before the window closed was stored. The log had no framework exception. |
| Full suite, last code commit | `flutter test --coverage --concurrency=6 test` and the three browser suites in Chrome, at `872a9d45` | 1,128 passed in 70 s, and 14 passed. `dart format` changed nothing and `flutter analyze --fatal-infos --fatal-warnings` found no issues. |
| Full suite on a Mac | `flutter test --concurrency=5 test` on macOS 27.3.1 at `ced19bd0` | 1,178 passed in 39 s. The first run there failed in `app_providers_test.dart`, which asked the path plugin for the Downloads folder and got no answer on macOS. `14ff93a5` gives the test a folder of its own. |

## Review

A second model reviewed the first 22 commits (`dfd069b1` to `6cb12577`). It reversed each production change and ran the new tests against the old code. It accepted 19 commits and asked for changes to three. All three were reproduced here and fixed.

| Review ID | Commit reviewed | Problem | What was done |
| --- | --- | --- | --- |
| KIMI-FLUTTER-01 | `f7995492` (MS-FLUTTER-06) | The check for a next call ran before playback was started. Starting playback waits for the output device, so a sound could still start in the next call and replace its handle. | `9ff8e559` checks again once playback has started and cancels a stale sound. Two tests hold the playback open. |
| KIMI-FLUTTER-02 | `dd7005bf` (MS-FLUTTER-11) | Two writes of one audio setting had no order, so an older value could be the one stored. | `67f06033`, then the same fix for three more controllers. Recorded as MS-FLUTTER-30. |
| KIMI-FLUTTER-03 | `6cb12577` (MS-FLUTTER-18) | The test of a second ringtone selection could pass without the queue when the conversion took longer than the 300 ms it watched. | `b73af34c` moves the turns into `TurnQueue`, tests it on its own, and the overlap tests read a state that shows the turn. |

Four more reviews followed. They cover `6cb12577` to `7ce057be`, `7ce057be` to `c1be3fa1`, `c1be3fa1` to `9ba111b4`, and the ones after that to `03992215`.

| Review ID | Problem | What was done |
| --- | --- | --- |
| KIMI-FLUTTER-04 | A closing window did not wait for settings in the queue. | MS-FLUTTER-64 |
| KIMI-FLUTTER-05 | A click on the hidden remove button of a draft file removed it. | MS-FLUTTER-68 |
| KIMI-FLUTTER-06 | A failed read replaced the stored overlay. | MS-FLUTTER-65 |
| KIMI-FLUTTER-07 | The backend could take over two noise suppression models in either order. | MS-FLUTTER-67 |
| KIMI-FLUTTER-08 | A screenshare save that fails had no test. | `beb9c39e` |
| GLM-FLUTTER-10 | A start on which the stored overlay cannot be read fails like any other failed read. | A note. No change. |
| GLM-FLUTTER-11 | A ringtone that can never be read was only logged. | MS-FLUTTER-71 |
| GLM-FLUTTER-12 | A model that fails stayed selected. | MS-FLUTTER-72 |
| GLM-FLUTTER-13 | A phone got no chance to store waiting settings. | MS-FLUTTER-70 |
| GLM-FLUTTER-14 | Three of the queues had no test for the closing window. | `3d216300` |
| GLM-FLUTTER-15 | A cancelled drag of the overlay would not be stored. | It is. Flutter reports such a drag as ended, and `bb203a8b` shows it. |
| KIMI-FLUTTER-09 | An early write on a phone could replace a newer value. | Reproduced. Fixed in `a9ede0a0`, which `ed8f37eb` replaced. See MS-FLUTTER-70. |
| KIMI-FLUTTER-10 | A stored overlay size of zero or less was kept. | Reproduced and fixed in `1491eff2`. See MS-FLUTTER-73. |
| KIMI-FLUTTER-11 | A failed model choice could go back to a model that an earlier choice was just replacing. | Reproduced and fixed in `37a660bf`. See MS-FLUTTER-72. |
| GLM-LATE-01 | After a wait that ran out, a repeated write could still replace a newer value. | The repeats are gone. See MS-FLUTTER-70. |
| GLM-LATE-02 | The number of repeated writes doubled with each late one. | The repeats are gone. |

The last review accepted `37a660bf`, `1491eff2` and the test commits. `ed8f37eb`, which changes the queue and its five callers, and the test commits `b5176c93` and `872a9d45` came after it and have not been reviewed.

## Candidates from the first reading

A reading pass before the campaign left five candidates for this area.

| Candidate | Claim | Verdict |
| --- | --- | --- |
| F1 | A volume slider waits for its preference write before the call hears it. | Confirmed for a slow and for a failing write (MS-FLUTTER-11). The claim that the store completes writes out of order was confirmed later with a store that parks writes (MS-FLUTTER-30). On a real platform channel the writes of one isolate are answered in order, so reaching it on a device is not shown. |
| F2 | The reason a call ended and its sound arrive after the sound asset loads, into whatever call is on screen. | Confirmed (MS-FLUTTER-06). |
| F3 | A device list that arrives after `AudioDevices` is disposed crashes. | The mechanism is confirmed (MS-FLUTTER-08). The crash is refuted. The assertion was caught and logged, and the app never disposes this controller. |
| F4 | The loss window holds 101 samples and can scale to a stale maximum. | Confirmed (MS-FLUTTER-01). |
| F5 | Two changes of the custom ringtone can run at once. | Confirmed (MS-FLUTTER-18). It is reachable because the guard is a flag in the State of the settings section, which a new State does not have. |

## Stored rooms and contacts that cannot be read

This question came from the review of the rooms area. The behavior is as it was before the campaign. The owner accepted it on 2026-12-28, which is option 1 below.

**What happens now.** A one-off probe on the current code with the real bridge gave this.

| What is stored | After a start | After the next save of that kind |
| --- | --- | --- |
| One contact with an unreadable peer ID beside a good one | The good one loads. | The damaged one is gone from storage. |
| One room with an unreadable member ID beside a good one | The good one loads. | The damaged one is gone from storage. |
| Text that is not a JSON object, such as a file cut short | The profile loads without any contacts or without any rooms. | All of them are gone from storage. |

- **When the next save comes.** Any change to a contact, such as a new name or a moved volume slider, writes all contacts of the profile. Any change to a room writes all rooms. Closing the edit dialog of a contact is enough.
- **What the user sees.** Nothing on screen. The log names the record, its storage key and the reason (MS-FLUTTER-44).
- **What it costs.** The backend admits only the contacts it was given, so a contact that is left out can no longer call. A room can be put back with its details from another member.
- **What can cause it.** A damaged disk, another program, or a version that stored something this one cannot read. The app itself does not store a record it cannot read.

**Options.**

| Option | What it gives | What it costs |
| --- | --- | --- |
| 1. Leave it | No work. | Data is lost without a word to the user. |
| 2. Say so at startup, as the app does for a lost custom ringtone | The user knows which contacts or rooms are missing and can add them again. | The data is still lost with the next save. One more dialog and its tests. |
| 3. Keep the records that cannot be read, and write them back with every save | Nothing is lost, and a later version or a repaired record is read again. | The profile holds the raw records beside the loaded ones. There has to be a way to delete one, or it stays forever. Text that is not JSON cannot be merged this way. |
| 4. Copy the stored text to a second key before the first save that would drop something | Covers the damaged record and the damaged text alike, and leaves the save as it is. | The copy holds contacts, so deleting a profile has to delete it too. Someone has to restore it by hand unless the app offers it. |

Options 2 and 4 together would tell the user and keep the data, with the least change to the save itself.

## The network notice and form of #220

#220 was merged into the campaign in `96d9b0e4`. This section covers its changes to `lib/app.dart`, `network_settings_controller.dart`, the networking form, `settings/view.dart` and `call_controls.dart`, and the merge of the form with the campaign's lock during an earlier save. The work is on `codex/msc-ui`. The Android side is in [tooling.md](tooling.md#android-after-220).

**Findings.** MS-FLUTTER-82, 83 and 84 above, all fixed. The merge itself is right: a second visit to the form while skipped servers are being replaced stays locked, and then shows the new servers after a save and the stored ones with their errors after a refusal.

### Mutants

The campaign's script made one mutant per place and operator on every line that the merge changed, and in every function of the new flow. Each ran against the test files of its source file. Mutants of styling values are left out.

| File | Mutants | Caught | Do not compile | Open |
| --- | --- | --- | --- | --- |
| `app.dart` | 35 | 29 | 5 | 1 |
| `controllers/network_settings_controller.dart` | 61 | 44 | 12 | 5 |
| `screens/settings/sections/networking.dart` | 109 | 91 | 6 | 12 |
| `settings/view.dart`, `call_controls.dart` | 0 | | | |

The first run had the first new tests already and left 22 of 199 open. Four of them showed a gap, and a test closes each: a second read of the stored settings, the check of what is typed outside a review, the note of a saved form after a failed save, and the DNS part of the notice on its own.

The 18 that are open:

| Where | Mutants | Reason |
| --- | --- | --- |
| The three log lines of the controller | 3 | Diagnostic only |
| `await network.acknowledgeDnsRemoval()` without the `await` | 1 | The order of the removal and the next page cannot be seen |
| `customDnsRemoved` starts as true | 1 | `init` sets it before anything reads it |
| `acknowledgeDnsRemoval` clears the keys also when no DNS server was in use | 1 | It removes three keys that no version reads |
| The form checks the saved settings also when nothing was skipped | 1 | Settings that were not skipped pass the same check |
| The listen port is parsed without `trim()` | 1 | `int.tryParse` ignores the spaces itself |
| `saveChanges` during a call, with an error of its own check, or with nothing to save | 8 | The Save button is disabled or hidden then and nothing else calls the function, or `unsavedChanges` is true already |
| `_keepUnsaved` sets `unsavedChanges` and clears the saved note | 2 | The first is true already. The second shows only within two seconds of a saved form |

44 mutants were written by hand for the flow itself, such as a notice before the privacy notice, a removal of the DNS keys before the notice was read, Review Settings that opens another section, skipped servers that are used anyway, a refusal that stores the settings in use, and a form that opens with the settings in use. 41 were caught at once. The other three led to two tests, for the section that the settings button opens and for the room that the page leaves to the keyboard, and to running the layout test against the form.

### Stress and hostile input

| Case | Result |
| --- | --- |
| What version 2.11 stored: a custom DNS server, one public HTTP relay, one private HTTP relay, one HTTPS relay and a public HTTP Pkarr relay | The private and the HTTPS relay are in use, the default discovery is in use, and the store is untouched. Every version since 2.9 stored these keys in the same form |
| A switch that is on without its values, and values behind a switch that is off | The defaults, with no notice. Covered before #220 too |
| 18 stored addresses that only look safe, such as `http://172.32.0.1`, `http://localhost.example.com`, `http://example.com#@192.168.1.1` and a name behind a right-to-left override | All skipped, as relay and as Pkarr relay. 10 addresses that are safe without HTTPS are used |
| A value of another type in each of the seven keys | MS-FLUTTER-82 |
| The notice together with the note about a temporary profile, the privacy notice and a lost ringtone | They come one after the other, in that order |
| Review Settings | The networking form opens. The notices about sounds and updates wait until the settings are closed |
| Later, then the next start | The notice returns without the DNS part, for as long as servers are skipped |
| The app ends while the notice is open | Nothing is removed, and the next start shows it again |
| The app goes behind another one while the notice is open | The notice is still there, and nothing was removed meanwhile |
| The notice is tapped away | It counts as read. No settings page opens |
| The old DNS keys cannot be removed | No error is shown, and the next start shows the notice again |
| A save that the backend refuses while servers are skipped | The typed addresses stay, the stored ones stay stored, and the next keystroke is checked again |
| A call that starts during a save | The form stays locked until both have ended, and the refused settings can be saved after the call |
| A second visit to the form while the first save runs | See above |
| The notice and the form at 915 by 411, 640 by 360 and 411 by 915, at text sizes 1.0 and 2.0 | MS-FLUTTER-83. In a low window at twice the text size the buttons of the notice are reached by scrolling |

### Left to the owner

- **Later has no end.** While servers are skipped the notice returns at every start. Nothing but a change of the settings stops it. That reads as intended.
- **Old DNS keys that nothing removes.** An address behind a DNS switch that is off stays in the store, and a DNS switch that is on without an address still shows the notice. No version that was released leaves either state behind without an interrupted save.
- **The validator.** The form and the start use one Rust function. From the Dart side it takes `http://user:pw@192.168.1.1` and stores the password in the preferences, it takes `http://2130706433` and `http://0x7f.0.0.1` as the loopback addresses they are, and it takes an address with a line break in it, which the URL parser drops. It also takes `http://192.168.1.1\@evil.example` and `http://1.1.1.1 &@192.168.1.1# @3.3.3.3`, which the parser reads as `192.168.1.1`. None of them reaches a public server over HTTP. They are noted for the Rust side.
- **The menu at twice the text size.** Review Settings opens the networking section, whose entry lies below the visible part of the menu in a low window. The section itself is on screen.

## What was not covered

- **Devices.** The app ran on a Mac with macOS 27.3.1 and in the iOS Simulator with iOS 27.3 on 2026-12-29. No phone and no Windows machine was used, and the platform branches for them ran on Linux with the platform overridden where Flutter allows it. The Mac app could only be built unsigned, so its sandbox and its keychain were not tried. A call on macOS with the microphone allowed was not tried either, because macOS had refused it to the account. The native overlay was not tried. That the stores of a phone keep the order of their writes was read in their source and not measured.
- **Entry points.** `main.dart`, `mock_main.dart` and `driver_main.dart` need the real bridge and a window, and `rust_init_web.dart` needs the WebAssembly build. Only `startBackend` has tests. The Linux app was started and used briefly.
- **Showing a file in its folder.** The commands for Explorer, Finder and `xdg-open` start another program, and no test runs them.
- **Limits of the last mutation pass.** The open mutants of `lib/ui/`, whose files have not changed since the second pass, met only test files that changed themselves, and not those of which only a shared helper changed. A few of them may be caught by now and still be listed as open.
- **Styling values.** Most did not run, as the table shows.

## Suspected and not fixed

Nothing is left from the first part of the campaign. Its seven suspicions were confirmed later and are fixed as MS-FLUTTER-40 to 43 and 45 to 47.

| Where | What | Why it is open |
| --- | --- | --- |
| `lib/controllers/profiles_controller.dart` | Stored contacts and rooms that cannot be read are dropped by the next save. | Accepted by the owner. See the section on them. |
