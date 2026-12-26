# AGENTS.md

Telepathy is a Flutter app (`lib/`) on a Rust workspace (`rust/`). Run commands from the repository root.

- `lib/core/rust/*` and `rust/telepathy-core/src/frb_generated.rs` are generated. Read the Rust source instead, and regenerate them with the `frb-bindings` skill after changing a public `telepathy-core` member.
- `docs/CONCEPTS.md` is the only glossary. Don't create a root `CONCEPTS.md`.
- `docs/solutions/` records past problems and their fixes. Search its frontmatter (`module`, `tags`, `problem_type`) when working in an area it covers.

## Read for the task

Nothing loads these files automatically. Read the ones that match the task before starting that part of it.

| When | Read |
| --- | --- |
| Writing, changing or reviewing a test | `.agents/rules/testing.md` |
| Adding or changing a Rust type, its fields or a public API | `.agents/rules/rust-api-design.md` |
| Editing this file, a rule, a skill or any other instructions for agents | `.agents/rules/agent-guidance.md` |
| Adding or renaming a CI job, a build target or a top-level directory, or making a test read a file outside its own area | `docs/CI.md` |

Skills are in `.agents/skills/<name>/SKILL.md`:

| When | Skill |
| --- | --- |
| Adding or restyling a Flutter screen or component, or adding a UI dependency | `flutter-ui` |
| Driving the real app on headless Linux | `linux-gui-debugging` |
| Running Rust tests | `rust-testing` |
| Changing public `telepathy-core` members or the `flutter_rust_bridge` version | `frb-bindings` |
| Changing video sessions, screenshare or Flutter video state | `video-sessions` |
| Running the end-to-end system tests | `system-tests` |
| Diagnosing a failed system test | `system-test-artifact-analysis` |

## Conventions

- Build Flutter UI from `package:flutter/widgets.dart` and `package:telepathy/ui/ui.dart`, never Material or Cupertino, and read design values from `context.tp`.
- Tests run code. They never assert on the text of docs, source, scripts, workflows or config.
- Order the top-level items of a Rust file as `mod` and `use` (including `pub use`), `const` and `static`, `type`, then `struct`, `enum` and `trait` with their `impl` blocks, then free functions, then the test module. Add a new item to its group. If the file follows another order, put the item next to others of its kind and leave the rest in place.
- The system tests clean up after themselves. Run them, including the privileged runner, without asking.

## Checks

After Rust edits, where the package is `telepathy_core`, `telepathy-audio` or `telepathy-cli`:

```sh
cargo fmt --manifest-path rust/Cargo.toml --all
cargo clippy --manifest-path rust/Cargo.toml -p <package>
```

After Dart edits:

```sh
dart format .
flutter analyze --fatal-infos --fatal-warnings
cargo build --manifest-path rust/Cargo.toml -p telepathy_core --lib
flutter test test
```

Some Flutter tests load the debug `telepathy_core` library, so build it before `flutter test`.
