# AGENTS.md

Telepathy is a Flutter app (`lib/`) on a Rust workspace (`rust/`). Run commands from the repository root.

- `lib/core/rust/*` and `rust/telepathy-core/src/frb_generated.rs` are generated. Read the Rust source instead, and regenerate them with the `frb-bindings` skill after changing a public `telepathy-core` member.
- `docs/CONCEPTS.md` is the only glossary. Don't create a root `CONCEPTS.md`.
- `docs/solutions/` records past problems and their fixes. Search its frontmatter (`module`, `tags`, `problem_type`) when working in an area it covers.

## Read for the task

Nothing loads these files automatically. Read the ones that match the task before starting that part of it.

| When | Read |
| --- | --- |
| Adding code to a file, adding, moving or splitting a file or module, or reviewing such a change | `.agents/rules/code-layout.md` |
| Writing, changing or reviewing a test | `.agents/rules/testing.md` |
| Writing a comment longer than two lines, or reviewing or trimming comments | `.agents/rules/comments.md` |
| Adding or changing a Rust type, its fields or a public API | `.agents/rules/rust-api-design.md` |
| Editing this file, a rule, a skill or any other instructions for agents | `.agents/rules/agent-guidance.md` |
| Adding or renaming a CI job, a build target or a top-level directory, or making a test read a file outside its own area | `docs/CI.md` |

Skills are in `.agents/skills/<name>/SKILL.md`:

| When | Skill |
| --- | --- |
| Adding or restyling a Flutter screen or component, or adding a UI dependency | `flutter-ui` |
| Changing or reviewing the Terms of Service (`docs/TERMS.md`) or Privacy Policy (`PRIVACY.md`) | `update-legal-versions` |
| Driving the real app on headless Linux | `linux-gui-debugging` |
| Running Rust tests | `rust-testing` |
| Changing public `telepathy-core` members, including their doc comments, or the `flutter_rust_bridge` version | `frb-bindings` |
| Changing video sessions, screenshare or Flutter video state | `video-sessions` |
| Running the end-to-end system tests | `system-tests` |
| Diagnosing a failed system test | `system-test-artifact-analysis` |

## Conventions

- Build Flutter UI from `package:flutter/widgets.dart` and `package:telepathy/ui/ui.dart`, never Material or Cupertino, and read design values from `context.tp`.
- When a change alters what the app shows, put screenshots of the affected screens in the pull request description. Reference the local files in the body, as in `![Alt text](/tmp/shot.png)`, and pass each one to `gh pr create` or `gh pr edit` with `--attach`, which uploads it and rewrites the link. This needs `gh` 2.99 or later. Don't commit the screenshots to any branch.
- Tests run code. They never assert on the text of docs, source, scripts, workflows or config.
- Comment only what a competent reader would get wrong from the code, usually in one or two lines. Leave out narration of the code, bug history and how other modules work.
- Give each file one subject and a name that says which, and split a file or folder in the change that makes it outgrow that. Tests longer than a few short functions go in files of their own, not at the end of production code.
- Order the items of a Rust file, and of each inline module, as `mod`, `use` (including `pub use`), `const` and `static`, `type`, then `struct`, `enum` and `trait`, each directly followed by its `impl` blocks, then free functions, then one test module. Tests, benches and examples follow it too. Add a new item to its group, not next to the code that uses it.
- The system tests clean up after themselves. Run them without asking, as your normal user. `run-privileged.sh` is only for CI.

## Checks

After adding code or files in any language:

```sh
python3 .github/scripts/check_layout.py
```

After Rust edits, where the package is `telepathy_core`, `telepathy-audio` or `telepathy-cli`:

```sh
cargo fmt --manifest-path rust/Cargo.toml --all
cargo clippy --manifest-path rust/Cargo.toml -p <package> --all-targets --all-features
```

Clippy reports most items that are out of order. Move the item instead of allowing the lint.

After Dart edits. In a new worktree run `flutter pub get` first, because without it `dart format` uses another style and changes hundreds of files:

```sh
dart format .
flutter analyze --fatal-infos --fatal-warnings
cargo build --manifest-path rust/Cargo.toml -p telepathy_core --lib
flutter test test
```

Some Flutter tests load the debug `telepathy_core` library, so build it before `flutter test`.

## Code Review Rules

- Look at the files and folders as the change leaves them, not only at the added lines, and ask for a split in the same pull request when:
  - a file now covers a second subject, or its name no longer says what is in it, even if CI's size limits still pass
  - a new file is in a folder it doesn't belong to, or a module has a name that fits anything
  - unit tests are added inline to a file that already has more than a few, or could run through the public API as integration tests
  - a limit in `check_layout.py` is raised, or a file is excluded from it
  - a fixture, a test double or test-only code is added to a production module
- Flag Rust items that break the order under Conventions, and ask for a fix before approving. CI runs Clippy only on library and binary code for Linux, so check these in the diff:
  - items in tests, benches, examples and code for other platforms
  - an `impl` block that is not directly after its type or trait
  - a second test module in a file, or code after the test module, including after a `mod tests;` line
- Flag added or changed comments that narrate the code, tell a bug's history, describe another module or run past four lines without need, and comments that the change makes false. `.agents/rules/comments.md` says what is worth keeping and where the rest goes.
