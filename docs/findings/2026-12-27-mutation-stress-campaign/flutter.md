# Flutter app: mutation and stress campaign

Area `flutter` of the campaign of 2026-12-27. It covers every file under `lib/` that is not generated, and the tests under `test/`. The base is `a485f97b` and the work is on the branch `codex/msc-flutter`.

## Result

| | |
| --- | --- |
| Findings | 39 IDs. 21 are production bugs, all fixed with a test that failed before the fix. 18 are missing or weak tests, all closed with tests. |
| Bugs of medium severity | MS-FLUTTER-02, 03, 04, 05, 10, 11, 12, 30 and 35 |
| Bugs of low severity | MS-FLUTTER-01, 06, 07, 08, 09, 13, 14 and 18 to 22 |
| Security | No security finding. Hostile text and file names from a peer were put through the chat (MS-FLUTTER-29) and stored data was damaged on purpose (MS-FLUTTER-12, 27). |
| Tests | 611 passed and 2 skipped at the base. 830 passed and 2 skipped now. Line coverage of the files under `lib/` that are not generated went from 6,112 of 6,788 lines (90.0%) to 6,466 of 6,838 (94.6%). |
| Mutants | 4,970 mutants. 1,959 were caught in the first pass and 568 more by the end, 7 timed out, 318 do not compile, 624 are styling values that did not run, and 1,473 are open. Every open mutant has a class and a reason below. |

The fixes are also described in two notes under `docs/solutions/`. [Flutter work that finishes after its page, its call or its turn](../../solutions/runtime-errors/flutter-work-outlives-its-page-call-or-turn-2026-12-27.md) covers the races. [Flutter boundaries, orderings and long names that no test reached](../../solutions/ui-bugs/flutter-boundaries-orderings-and-long-names-2026-12-27.md) covers the rest.

## Method

**Baseline.** `flutter test --coverage --concurrency=6` at `a485f97b` gave 611 passed and 2 skipped in 4 min 36 s, with 6,112 of 6,788 lines covered (90.0%).

**Mutation.** Dart has no maintained mutation tool, so a script did the work. It is kept outside the repository. It blanks comments and strings, generates one mutant per place and operator, writes it into a copy of the worktree, and runs `flutter test --fail-fast` on the test files that cover the mutated line according to a coverage map with one entry per test file. A mutant that does not compile is unviable. A run that exceeds four times the usual time of its tests is a timeout.

| Operator | Change |
| --- | --- |
| `cond-false`, `cond-true` | A whole condition becomes `false` or `true` |
| `negate`, `logic`, `eq` | `!x` to `x`, the logical and/or operators swapped, `==` and `!=` swapped |
| `rel-boundary` | `<` to `<=` and the like |
| `arith`, `incdec`, `num`, `bool` | Operators swapped, a number moved by one, a boolean literal flipped |
| `member` | A call replaced by its opposite or removed, such as `first` to `last` or `.trim()` dropped |
| `del-stmt`, `del-assign`, `del-jump` | A statement, an assignment, or a `return`, `break` or `continue` removed |
| `unawait` | An `await` removed |

The files ran in four groups.

| Group | Files | Tests per mutant |
| --- | --- | --- |
| 1 | Controllers, the core event handler, utilities, models and constants | The five test files closest to the line, then every other test file that covers it |
| 2 | Widgets, the home page and `app.dart` | As group 1 |
| 3 | `lib/screens/settings/**` | As group 1 |
| 4 | `lib/ui/**`, the mock backend, the entry points and the index files | The closest test files only, six at first and three for the second half. No number, arithmetic, boolean or await operators. |

A number inside a padding, a size, a radius or a color counts as a styling value. One in eight of them ran.

**Last pass.** After the tests of this campaign were written, every mutant of groups 1 to 3 that was still open ran again. It was mapped onto the final source by the text of its line and met the test files that changed after it had survived, three at most. Mutants on lines that a fix added or changed met the normal selection. Group 4 ran last, against the final tests, and had no second pass.

**Faults of the tool.** Three faults were found and corrected during the campaign. In groups 1 and 2 the first pass called a line untested when the coverage map had no entry for exactly that line. All 372 mutants reported that way ran again with the nearest covered line, and 227 of them were covered after all. For a short time two runners of group 4 shared their working copies. Every result from that time was dropped and run again. The first pass of group 2 chose its tests from a coverage map made at the base, so test files that the campaign had added by then were not tried. The last pass therefore ran the open mutants of group 2 against every test file changed since the base.

## Mutants per file

| File | Mutants | Caught in the first pass | Caught by tests of the campaign | Timed out | Unviable | Styling value, not run | Line rewritten by a fix | Open | What is open |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `app.dart` | 64 | 10 | 32 | 0 | 4 | 0 | 0 | 18 | open 4, mounted 2, unawait 6, no test 6 |
| `controllers/audio_devices_controller.dart` | 43 | 1 | 36 | 0 | 0 | 1 | 0 | 5 | log 1, release 2, platform 2 |
| `controllers/audio_settings_controller.dart` | 89 | 34 | 26 | 0 | 12 | 0 | 16 | 2 | open 1, unawait 1 |
| `controllers/chat_controller.dart` | 185 | 129 | 29 | 0 | 9 | 0 | 0 | 24 | open 15, named 7, equivalent 2 |
| `controllers/chat_input_controller.dart` | 93 | 24 | 10 | 0 | 15 | 0 | 0 | 44 | open 8, no test 7, log 5, release 1, platform 23 |
| `controllers/interface_controller.dart` | 8 | 3 | 4 | 0 | 1 | 0 | 0 | 0 |  |
| `controllers/network_settings_controller.dart` | 108 | 42 | 25 | 0 | 17 | 0 | 3 | 23 | open 1, unawait 14, no test 5, log 3 |
| `controllers/preferences_controller.dart` | 56 | 32 | 6 | 0 | 5 | 0 | 5 | 8 | open 4, unawait 3, log 1 |
| `controllers/profiles_controller.dart` | 400 | 137 | 53 | 0 | 52 | 0 | 0 | 158 | open 74, unawait 22, no test 19, log 40, named 1, equivalent 2 |
| `controllers/state_controller.dart` | 218 | 148 | 50 | 0 | 0 | 2 | 0 | 18 | open 9, release 9 |
| `controllers/statistics_controller.dart` | 21 | 0 | 14 | 0 | 0 | 0 | 0 | 7 | open 6, named 1 |
| `core/constants/app_constants.dart` | 10 | 0 | 0 | 0 | 0 | 4 | 0 | 6 | named 6 |
| `core/constants/audio_constants.dart` | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | named 4 |
| `core/constants/network_constants.dart` | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | named 1 |
| `core/constants/overlay_constants.dart` | 8 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | no test 1, style 2, named 5 |
| `core/core_event_handler.dart` | 49 | 27 | 3 | 0 | 11 | 0 | 4 | 6 | open 4, no test 1, log 1 |
| `core/rust_init_web.dart` | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | no test 2 |
| `core/testing/mock_backend.dart` | 59 | 7 | 0 | 0 | 1 | 6 | 0 | 45 | open 11, no test 34 |
| `core/utils/asset_loader.dart` | 9 | 0 | 7 | 0 | 0 | 0 | 0 | 2 | unawait 2 |
| `core/utils/clipboard_extensions.dart` | 6 | 1 | 1 | 0 | 0 | 0 | 0 | 4 | open 1, no test 3 |
| `core/utils/console.dart` | 30 | 21 | 0 | 0 | 3 | 0 | 0 | 6 | open 1, log 3, named 2 |
| `core/utils/dialog_utils.dart` | 40 | 17 | 4 | 4 | 1 | 1 | 0 | 13 | open 10, mounted 1, log 2 |
| `core/utils/file_name.dart` | 20 | 17 | 1 | 0 | 0 | 0 | 0 | 2 | open 2 |
| `core/utils/file_utils_native.dart` | 29 | 18 | 1 | 0 | 2 | 0 | 0 | 8 | open 3, unawait 1, log 4 |
| `core/utils/file_utils_web.dart` | 5 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | no test 4, log 1 |
| `core/utils/format_utils.dart` | 37 | 0 | 28 | 0 | 3 | 0 | 4 | 2 | open 2 |
| `core/utils/frontend_errors.dart` | 11 | 9 | 2 | 0 | 0 | 0 | 0 | 0 |  |
| `core/utils/incoming_call.dart` | 14 | 12 | 0 | 0 | 1 | 0 | 0 | 1 | mounted 1 |
| `core/utils/io_shim_native.dart` | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | platform 2 |
| `core/utils/io_shim_stub.dart` | 13 | 0 | 0 | 0 | 0 | 0 | 0 | 13 | no test 13 |
| `core/utils/layout_context.dart` | 5 | 1 | 4 | 0 | 0 | 0 | 0 | 0 |  |
| `core/utils/microphone_permission.dart` | 12 | 9 | 0 | 0 | 1 | 0 | 0 | 2 | log 2 |
| `core/utils/room_format_utils.dart` | 28 | 14 | 6 | 0 | 1 | 0 | 0 | 7 | open 5, named 2 |
| `core/utils/shell_runner_native.dart` | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | no test 4 |
| `core/utils/shell_runner_web.dart` | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | log 2 |
| `core/utils/sound_effects.dart` | 5 | 3 | 0 | 0 | 2 | 0 | 0 | 0 |  |
| `core/utils/turn_queue.dart` | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |  |
| `core/utils/unseen_call.dart` | 9 | 7 | 0 | 0 | 0 | 0 | 0 | 2 | unawait 1, log 1 |
| `core/utils/update_checker.dart` | 35 | 24 | 5 | 0 | 0 | 1 | 0 | 5 | open 4, log 1 |
| `driver_main.dart` | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | no test 1 |
| `main.dart` | 50 | 0 | 0 | 0 | 0 | 0 | 0 | 50 | no test 47, log 3 |
| `mock_main.dart` | 24 | 0 | 0 | 0 | 0 | 0 | 0 | 24 | no test 22, platform 2 |
| `models/chat_entry.dart` | 8 | 2 | 1 | 0 | 4 | 0 | 0 | 1 | open 1 |
| `models/overlay_config.dart` | 1 | 0 | 0 | 0 | 1 | 0 | 0 | 0 |  |
| `models/profile.dart` | 1 | 0 | 0 | 0 | 1 | 0 | 0 | 0 |  |
| `models/room.dart` | 3 | 2 | 0 | 0 | 1 | 0 | 0 | 0 |  |
| `models/temporary_config.dart` | 1 | 0 | 0 | 0 | 1 | 0 | 0 | 0 |  |
| `screens/home/home_page.dart` | 24 | 5 | 1 | 0 | 0 | 15 | 0 | 3 | open 1, style 2 |
| `screens/settings/header.dart` | 10 | 1 | 0 | 0 | 0 | 7 | 0 | 2 | open 1, style 1 |
| `screens/settings/logs.dart` | 3 | 2 | 0 | 0 | 0 | 1 | 0 | 0 |  |
| `screens/settings/menu.dart` | 20 | 1 | 0 | 0 | 0 | 13 | 0 | 6 | open 4, style 2 |
| `screens/settings/sections/audio_settings.dart` | 184 | 81 | 18 | 0 | 15 | 34 | 0 | 36 | open 22, mounted 3, unawait 2, no test 1, log 1, platform 3, style 4 |
| `screens/settings/sections/audio_video.dart` | 9 | 0 | 0 | 0 | 0 | 1 | 0 | 8 | platform 7, style 1 |
| `screens/settings/sections/general.dart` | 42 | 16 | 5 | 0 | 4 | 9 | 0 | 8 | open 5, unawait 1, release 1, style 1 |
| `screens/settings/sections/networking.dart` | 245 | 106 | 48 | 0 | 12 | 19 | 0 | 60 | open 32, mounted 3, no test 5, release 8, platform 4, style 3, equivalent 3, defensive 2 |
| `screens/settings/sections/overlay/color_picker_dialog.dart` | 2 | 2 | 0 | 0 | 0 | 0 | 0 | 0 |  |
| `screens/settings/sections/overlay/overlay_position_widget.dart` | 109 | 80 | 10 | 0 | 0 | 5 | 0 | 14 | open 5, equivalent 9 |
| `screens/settings/sections/overlay/overlay_settings.dart` | 71 | 38 | 16 | 0 | 0 | 10 | 0 | 7 | open 4, unawait 1, style 2 |
| `screens/settings/sections/profiles.dart` | 109 | 58 | 3 | 0 | 4 | 16 | 0 | 28 | open 19, mounted 2, log 3, release 2, style 2 |
| `screens/settings/sections/screenshare_settings.dart` | 84 | 43 | 17 | 0 | 2 | 10 | 0 | 12 | open 10, mounted 1, style 1 |
| `screens/settings/view.dart` | 136 | 65 | 7 | 0 | 3 | 11 | 0 | 50 | open 40, mounted 4, unawait 1, release 2, platform 2, style 1 |
| `ui/components/tp_button.dart` | 50 | 15 | 0 | 0 | 0 | 18 | 0 | 17 | open 15, no test 2 |
| `ui/components/tp_color_picker.dart` | 146 | 31 | 0 | 2 | 6 | 48 | 0 | 59 | open 33, no test 4, release 2, painting 18, style 2 |
| `ui/components/tp_context_menu.dart` | 185 | 81 | 0 | 0 | 22 | 15 | 0 | 67 | open 46, mounted 6, no test 11, release 4 |
| `ui/components/tp_dialog.dart` | 22 | 7 | 0 | 0 | 0 | 9 | 0 | 6 | open 6 |
| `ui/components/tp_field_frame.dart` | 31 | 2 | 0 | 0 | 1 | 1 | 0 | 27 | open 23, release 1, painting 3 |
| `ui/components/tp_icon.dart` | 3 | 2 | 0 | 0 | 0 | 1 | 0 | 0 |  |
| `ui/components/tp_icon_button.dart` | 28 | 9 | 0 | 0 | 0 | 8 | 0 | 11 | open 11 |
| `ui/components/tp_misc.dart` | 19 | 1 | 0 | 0 | 1 | 8 | 0 | 9 | open 7, painting 2 |
| `ui/components/tp_select.dart` | 52 | 19 | 0 | 0 | 0 | 6 | 0 | 27 | open 25, no test 1, release 1 |
| `ui/components/tp_selectable_text.dart` | 10 | 5 | 0 | 0 | 4 | 0 | 0 | 1 | release 1 |
| `ui/components/tp_slider.dart` | 96 | 39 | 0 | 0 | 6 | 10 | 0 | 41 | open 34, no test 1, painting 6 |
| `ui/components/tp_surface.dart` | 3 | 1 | 0 | 0 | 0 | 0 | 0 | 2 | open 2 |
| `ui/components/tp_switch.dart` | 48 | 22 | 0 | 0 | 2 | 6 | 0 | 18 | open 18 |
| `ui/components/tp_tabs.dart` | 39 | 17 | 0 | 0 | 5 | 1 | 0 | 16 | open 12, no test 1, release 2, painting 1 |
| `ui/components/tp_text_field.dart` | 119 | 38 | 0 | 0 | 0 | 11 | 0 | 70 | open 49, no test 11, release 10 |
| `ui/components/tp_text_magnifier.dart` | 14 | 5 | 0 | 0 | 0 | 5 | 0 | 4 | open 2, platform 2 |
| `ui/components/tp_text_selection.dart` | 28 | 8 | 0 | 0 | 2 | 8 | 0 | 10 | open 8, painting 2 |
| `ui/components/tp_toast.dart` | 60 | 30 | 0 | 0 | 8 | 10 | 0 | 12 | open 6, mounted 4, release 2 |
| `ui/components/tp_tooltip.dart` | 13 | 3 | 0 | 0 | 0 | 5 | 0 | 5 | open 4, no test 1 |
| `ui/foundation/tp_density.dart` | 8 | 0 | 0 | 0 | 4 | 4 | 0 | 0 |  |
| `ui/foundation/tp_focus_ring.dart` | 19 | 3 | 0 | 0 | 1 | 1 | 0 | 14 | open 10, mounted 3, painting 1 |
| `ui/foundation/tp_platform.dart` | 5 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | open 5 |
| `ui/foundation/tp_pressable.dart` | 35 | 12 | 0 | 0 | 0 | 0 | 0 | 23 | open 23 |
| `ui/shell/tp_page_route.dart` | 61 | 37 | 0 | 0 | 0 | 7 | 0 | 17 | open 10, mounted 1, no test 3, release 3 |
| `ui/shell/tp_scroll_behavior.dart` | 2 | 0 | 0 | 0 | 0 | 2 | 0 | 0 |  |
| `ui/theme/tp_color_utils.dart` | 16 | 0 | 0 | 0 | 0 | 13 | 0 | 3 | open 3 |
| `ui/theme/tp_colors.dart` | 43 | 2 | 0 | 0 | 3 | 37 | 0 | 1 | style 1 |
| `ui/theme/tp_metrics.dart` | 19 | 0 | 0 | 0 | 0 | 19 | 0 | 0 |  |
| `ui/theme/tp_theme.dart` | 9 | 4 | 0 | 0 | 5 | 0 | 0 | 0 |  |
| `ui/theme/tp_typography.dart` | 23 | 0 | 0 | 0 | 0 | 23 | 0 | 0 |  |
| `widgets/call/call_controls.dart` | 97 | 52 | 2 | 0 | 9 | 22 | 0 | 12 | open 2, mounted 2, no test 1, platform 3, style 3, named 1 |
| `widgets/call/call_details_widget.dart` | 21 | 2 | 1 | 0 | 0 | 12 | 0 | 6 | open 3, style 3 |
| `widgets/call/room_details_widget.dart` | 48 | 13 | 2 | 0 | 4 | 20 | 0 | 9 | open 5, no test 1, style 3 |
| `widgets/chat/attachment_list.dart` | 8 | 2 | 0 | 0 | 2 | 2 | 0 | 2 | open 2 |
| `widgets/chat/attachment_menu.dart` | 37 | 6 | 0 | 0 | 9 | 0 | 0 | 22 | open 3, no test 8, log 3, platform 8 |
| `widgets/chat/chat_widget.dart` | 47 | 23 | 6 | 0 | 4 | 5 | 0 | 9 | open 6, release 2, style 1 |
| `widgets/chat/message_item.dart` | 14 | 2 | 0 | 0 | 0 | 8 | 0 | 4 | open 2, style 2 |
| `widgets/chat/selected_attachments.dart` | 15 | 0 | 0 | 0 | 0 | 9 | 0 | 6 | open 3, no test 2, style 1 |
| `widgets/common/audio_level.dart` | 34 | 0 | 0 | 1 | 2 | 7 | 0 | 24 | open 16, painting 1, style 5, named 2 |
| `widgets/common/gradient_chart.dart` | 42 | 4 | 0 | 0 | 1 | 6 | 0 | 31 | open 17, no test 1, painting 13 |
| `widgets/contacts/add_entry_dialog.dart` | 182 | 64 | 29 | 0 | 15 | 35 | 0 | 39 | open 22, no test 1, release 9, style 6, named 1 |
| `widgets/contacts/call_start_lifecycle.dart` | 27 | 16 | 8 | 0 | 2 | 0 | 0 | 1 | no test 1 |
| `widgets/contacts/contact_row_style.dart` | 3 | 0 | 0 | 0 | 0 | 3 | 0 | 0 |  |
| `widgets/contacts/contact_widget.dart` | 110 | 64 | 5 | 0 | 4 | 16 | 0 | 21 | open 10, mounted 3, unawait 2, no test 3, release 1, style 2 |
| `widgets/contacts/contacts_list.dart` | 56 | 6 | 0 | 0 | 5 | 25 | 0 | 20 | open 11, style 2, named 7 |
| `widgets/contacts/room_widget.dart` | 100 | 58 | 7 | 0 | 0 | 12 | 0 | 23 | open 9, mounted 4, unawait 3, no test 4, release 1, style 2 |
| `widgets/contacts/snap_scroll_physics.dart` | 30 | 0 | 28 | 0 | 1 | 0 | 0 | 1 | open 1 |
| `widgets/contacts/sorted_contacts_list.dart` | 20 | 3 | 7 | 0 | 1 | 0 | 0 | 9 | open 9 |
| `widgets/home/home_tab_view.dart` | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |  |
| **Total** | **4970** | **1959** | **568** | **7** | **318** | **624** | **32** | **1473** | |

The table has one row per file that got at least one mutant. Paths are below `lib/`.

- **Caught by tests of the campaign** counts mutants that were open after the first pass and are caught now. 188 of the 568 had been called untested by the tool fault described above, so tests that already existed may have caught some of them all along.
- **Open** includes 7 mutants on lines that a fix added or changed. 77 such mutants ran. 56 are caught, 10 do not compile and 4 timed out.
- **Timed out** mutants turn a loop into one that never ends. The run is stopped, so they count as caught.
- The script generates 5,683 mutants for the final source. 4,970 are in the table. The other 713 are the number, arithmetic, boolean and await mutants of group 4, which did not run.
- Before the campaign 1,966 of 4,007 mutants that could be judged were caught (49%). Now it is 2,534 of 4,007 (63%).

## What is open, by class

The last column of the table uses these classes.

| Class | Mutants | Kind | Reason |
| --- | ---: | --- | --- |
| open | 782 | weak test | A test runs the line and passes with the mutant. The largest groups follow below. |
| mounted | 40 | weak test | A `mounted` check after a wait. Catching it needs a test that closes the page during that wait. The campaign wrote such tests for the add dialog, the profile dialog, the update check and the screenshare, overlay and audio sections. These places are left. |
| unawait | 60 | weak test or equivalent | An `await` was removed, so the caller goes on before the call has finished. Where nothing afterwards reads its result, no test can see the order. They were not judged one by one. |
| no test | 232 | missing test | No test runs the line. Most are in the entry points, the mock backend, the web-only files and the error branches listed under "What was not covered". |
| log | 77 | equivalent for behavior | The removed statement writes to the debug console and does nothing else. |
| release | 64 | equivalent in a test | A removed `dispose`, `removeListener` or reset to null. A test cannot see it without leak tracking. |
| platform | 58 | unreachable on this platform | Behind `kIsWeb` or `Platform.is…`, or behind `ClipboardEvents.instance`, which is null outside the web. |
| painting | 47 | weak test | Inside a `CustomPainter`. No test compares pixels. |
| style | 55 | by design | A padding, size, radius, color or weight that was sampled and survived. |
| named | 40 | by design | A limit that the tests refer to by its name, so the expectation moves with the value. |
| equivalent | 16 | equivalent | The three initial values in `networking.dart` that `initState` overwrites. The comparisons in the overlay box where both sides assign the boundary value. `_callGeneration` starting at 1, which is only compared for equality. `BytesBuilder(copy: false)` and `toList(growable: false)`, which change speed only. |
| defensive | 2 | unreachable | `host.isEmpty` after a colon was found past the first character, and the "nothing differs" branch of a network save whose button only shows when something differs. |

No open mutant pointed to a production bug that is not listed as a finding. Several findings came from reading the code around a survivor or from writing its test. MS-FLUTTER-35 was found that way.

The largest groups of the classes `open` and `mounted` are these.

| Files | Mutants | What survives |
| --- | ---: | --- |
| `ui/components/*`, `ui/foundation/*`, `ui/shell/*`, `ui/theme/*` | 368 | Focus, hover, keyboard and disabled-state branches of the design-system components. Each mutant met at most three to six test files, so a test that was not tried may catch part of them. |
| `controllers/profiles_controller.dart` | 74 | The `notify` flags of the save helpers, the guards for a profile ID that is not in the list, the bookkeeping of an interrupted deletion, the four storage writes of a new profile, the session-only fallbacks and the trimming of stored text. |
| `screens/settings/view.dart` | 44 | The content width per section, the calls that animate the menu, the system-back path and the question before leaving unsaved network settings. |
| `screens/settings/sections/networking.dart` | 35 | Showing the saved values of a section that is switched on again, clearing old errors, the two guards at the start of a save and the warning rows. |
| `screens/settings/sections/audio_settings.dart` | 25 | The column width, the device callbacks, the slider ranges, the condition of the VBR row and the equality of the value the device selector listens to. |
| `screens/settings/sections/profiles.dart` | 21 | The alternating row colors and the disabled color of Set Active. |
| `widgets/contacts/add_entry_dialog.dart` | 22 | The focus request on opening, the trimming of the fields, closing after an entry was added and the shortened peer ID on a chip. |
| `widgets/contacts/contact_widget.dart`, `room_widget.dart`, `contacts_list.dart`, `sorted_contacts_list.dart` | 46 | The conditions for a live, pending or inactive row, the status set when a call starts, the width budget of the manager label and the conditions under which the sorted list is rebuilt. |
| `core/utils/dialog_utils.dart` | 15 | The bookkeeping of the incoming-call prompt after it closed. A second close and a timer that fires later both do nothing. |
| `controllers/chat_controller.dart` | 15 | A call that ends while a file is being read, attachments without a preview, and clearing the composer when its text is what was sent. |
| `widgets/common/audio_level.dart`, `gradient_chart.dart` | 34 | The geometry of the level bars and of the loss chart. |
| `core/testing/mock_backend.dart` | 11 | The scripted demo scenarios of the mock backend, which the tests use and do not check. |
| All other files | 119 | One to fifteen mutants per file, mostly a single condition or a removed notification. |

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

The column "Caught by tests of the campaign" in the table of mutants shows per file what these tests closed.

## Stress runs

All runs used `flutter test` on Linux with the debug `telepathy_core` library. The machine was shared and ran at a load of 50 to 60 on 20 cores throughout, which slows timers and file I/O and is itself part of the stress.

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

## Review

A second model reviewed the first 22 commits (`dfd069b1` to `6cb12577`). It reversed each production change and ran the new tests against the old code. It accepted 19 commits and asked for changes to three. All three were reproduced here and fixed.

| Review ID | Commit reviewed | Problem | What was done |
| --- | --- | --- | --- |
| KIMI-FLUTTER-01 | `f7995492` (MS-FLUTTER-06) | The check for a next call ran before playback was started. Starting playback waits for the output device, so a sound could still start in the next call and replace its handle. | `9ff8e559` checks again once playback has started and cancels a stale sound. Two tests hold the playback open. |
| KIMI-FLUTTER-02 | `dd7005bf` (MS-FLUTTER-11) | Two writes of one audio setting had no order, so an older value could be the one stored. | `67f06033`, then the same fix for three more controllers. Recorded as MS-FLUTTER-30. |
| KIMI-FLUTTER-03 | `6cb12577` (MS-FLUTTER-18) | The test of a second ringtone selection could pass without the queue when the conversion took longer than the 300 ms it watched. | `b73af34c` moves the turns into `TurnQueue`, tests it on its own, and the overlap tests read a state that shows the turn. |

The commits from `9ff8e559` on were not reviewed by the second model when this record was written.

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

This question came from the review of the rooms area. The behavior is as it was before the campaign, and what to do about it is a decision for the owner.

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
| Status | Fixed in `be83a563` |

**Mechanism.** Since MS-FLUTTER-30 a setting is written only after the write before it. MS-FLUTTER-64 waits for the queue when a window closes. A phone ends the app without asking, so a change behind a slow write was never handed over. Before the campaign every write reached the store at once.

**Trigger.** Changing a setting twice on Android or iOS while a write is slow, and leaving the app.

**Reproduction.** `go out when a phone app becomes …` in `app_window_test.dart`, for inactive, hidden, paused and detached, and `go out for a new room when a phone app is left` (GLM-FLUTTER-13). No device was used.

**Fix.** When the app leaves the front, every waiting write goes to the store at once. Each is written again in its turn if the app lives on, so an older write that ends late does not win. Contacts and rooms are included, unless a change to the profiles is under way. The desktop is left out, because its stores write one shared file, and two writes at once can damage it.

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
| Status | Fixed in `ebb25e91` |

**Mechanism.** The model was stored and shown before it was loaded, and nothing waited for the result. When it could not be loaded or the backend refused it, the page named a model that was not in use.

**Trigger.** A damaged model file.

**Reproduction.** The group `a noise suppression model that cannot be used` in `audio_settings_test.dart`, `denoise_model_test.dart`, and `a start with a model the backend refuses shows the built-in one` in `main_test.dart` (GLM-FLUTTER-12).

**Fix.** The page goes back to the model in use, or to Off, and shows the error. At startup the stored choice is kept for the next start, the page names the built-in model, and a dialog says so.

### MS-FLUTTER-73. A stored number outside its range shows as another value than the one in use

| | |
| --- | --- |
| Kind | bug |
| Severity | low |
| Location | `lib/controllers/audio_settings_controller.dart` and `lib/controllers/network_settings_controller.dart` |
| Status | Fixed in `a64e22c4` |

**Mechanism.** A slider stops at its end, while the backend was given the stored number. A stored volume of 100 dB showed as 15 and was used as 100. Codec bits that are not a number showed as 8.0, and the core used 2.0. An overlay place that is not finite ended the start, because `main` rounds it.

**Trigger.** A value written by another program. The app itself stores only what its sliders give.

**Reproduction.** `stored numbers no slider can reach are brought within its limits` in `audio_settings_controller_test.dart`, `stored bits that no peer accepts become the ones the core would use` and `stored overlay numbers that cannot be drawn become the default ones` in `network_settings_controller_test.dart`, and `stored codec bits show as what the backend receives` in `audio_settings_test.dart`. The codec case came from the review of the audio area.

**Fix.** The numbers are brought within the limits when they are loaded, and the sliders use the same limits. The listen port, the volume of a contact and the screenshare options already agreed.

## What was not covered

- **Web-only code.** `lib/core/utils/file_utils_web.dart`, `io_shim_stub.dart`, `shell_runner_web.dart` and `lib/core/rust_init_web.dart` compile only for the web. The three `*_web_test.dart` files find no tests on the Dart VM, so nothing here ran them. Every branch behind `kIsWeb` is in the same position, and so is every branch behind `Platform.isWindows`, `isMacOS`, `isAndroid` or `isIOS`. Their mutants are listed as unreachable on this platform.
- **Entry points.** `lib/main.dart`, `mock_main.dart` and `driver_main.dart` need the real bridge and a window. No widget test starts them. `shell_runner_native.dart` starts a process.
- **The session-only warning at startup.** `app.dart` shows a dialog when the profiles could not be read from secure storage. The app tests start from a working store, so its three lines have no test.
- **The mobile branches of the microphone permission** and the native side of the Windows overlay.
- **The fourth mutation group** (`lib/ui/**`, the mock backend and the small index files) ran with the condition, logic, equality, deletion and boundary operators only, and each mutant met at most the six test files closest to its line. The number, arithmetic, boolean and await operators were not run there. The machine ran at a load of about 55 on 20 cores for the whole campaign, and those operators hit mostly paddings, sizes and colors in these files. A survivor in this group can therefore be caught by a test file that was not tried.
- **The last pass** ran every open mutant of the first three groups against the test files that changed after it survived, at most three per mutant. It assumes that a test file which did not change still passes on a mutant it passed on before. A mutant that only the fourth or a later test file would catch is still listed as open.
- **Styling values.** Numbers inside paddings, sizes, radii and colors were sampled one in eight. The rest were not run.

## Suspected and not fixed

| Where | What | Why it is open |
| --- | --- | --- |
| `lib/screens/settings/sections/audio_settings.dart`, End Test | End Test awaits `endCall` and then sets the state to "not in a test". A call accepted during that wait would have its status set to Inactive. | Read only. It needs an incoming call inside the few milliseconds of `endCall`, and calls are refused during a test. |
| `lib/ui/components/tp_color_picker.dart` | The picker adopts the color it was opened with again when its route rebuilds with a new `pickerColor`. | Read only. Only the Windows overlay section opens it, and that section passes the same color until the dialog closes. |
| `lib/screens/settings/sections/networking.dart` | `int.tryParse` reads `0x50` as port 80, so a hex port is accepted and saved as its decimal value. | Confirmed by reading. Harmless, and left as it is. |
| `lib/core/utils/format_utils.dart`, `formatBandwidth` | A value just below a unit change shows four digits, such as `100.0`. | Cosmetic. |
| `lib/core/utils/dialog_utils.dart`, `acceptCallPrompt` | The title does not scroll or cut a very long nickname. | The nickname is local data. Not reproduced. |
| `lib/screens/settings/sections/overlay/overlay_position_widget.dart` | At its smallest size the box lies fully under its resize corner, so it can only be resized until it is larger. | Seen while writing MS-FLUTTER-34. Minor, Windows only. |
| `lib/screens/settings/sections/profiles.dart` | `_profileNameInput` is never disposed. | Left alone, because the create dialog can outlive the page and still uses it. |
