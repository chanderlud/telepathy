# AGENTS.md

## Paths

* Rust workspace: `rust/`
* Core: `rust/telepathy-core`
* Audio: `rust/telepathy-audio`
* System-test CLI: `rust/telepathy-cli`
* Flutter: `lib/`
* Flutter design system: `lib/ui/` (import `package:telepathy/ui/ui.dart`, tokens in `lib/ui/theme/`)
* Docs: `docs/`
* System tests: `system-tests/`
* Generated, never read/edit: `lib/core/rust/*`, `frb_generated.rs`

`docs/solutions/` holds documented solutions to past problems (bugs, best practices, workflow patterns), organized by category with YAML frontmatter (`module`, `tags`, `problem_type`) — relevant when implementing or debugging in documented areas. `docs/CONCEPTS.md` is the sole canonical concepts glossary for the shared domain vocabulary; root `CONCEPTS.md` must not be created or used.

Run all commands from the repository root.

## Checks

After Rust edits:

```sh
cargo fmt --manifest-path rust/Cargo.toml --all
cargo clippy --manifest-path rust/Cargo.toml -p <package>
```

Use package names such as `telepathy_core`.

After Dart edits:

```sh
flutter analyze --fatal-infos --fatal-warnings
dart format .
cargo build --manifest-path rust/Cargo.toml -p telepathy_core --lib
flutter test test
```

Format only after cleanup is complete. Some Flutter tests load the debug `telepathy_core` library through `test/support/native_rust_lib.dart`, so build it before `flutter test`.

## Restricted Test Environments

Agents have standing permission to run privileged test entrypoints, including non-interactive `sudo`, wherever the normal runner cannot work. A typical case is a sandboxed Coder workspace that blocks unprivileged user namespaces but allows `sudo`. No further user approval is needed.

A sandbox, missing namespace support, or a failed preflight is never a reason to skip a required suite. When the normal runner fails for an environmental reason, switch to the privileged runner (for system tests, `system-tests/run-privileged.sh` as described in the system-tests skill) and finish the run. Report a suite as unavailable only after the privileged path has also failed, and include the commands you ran and the errors they produced. "Could not run in this environment" without that evidence is an incomplete handoff.

This permission covers running the repository's test entrypoints, including wrapping them in a transient `sudo systemd-run --scope` with a higher task limit when the agent's own cgroup caps tasks (see the system-tests skill). It does not cover persistently changing host policy, such as sysctl, AppArmor, or systemd unit settings, unless the user asks for environment setup.

## Flutter UI

* Build UI from `package:flutter/widgets.dart` and `package:telepathy/ui/ui.dart`. Never import Material or Cupertino or add an `ignore: deprecated_member_use` comment. `test/architecture/design_system_test.dart` checks both imports and suppressions.
* Read colors, text styles, radii, spacing and durations from `context.tp`. Add a token in `lib/ui/theme/` before introducing a raw design value.
* After a visual change, check the affected screens in the running app (`flutter run -t lib/mock_main.dart` boots it on the mock backend) and include screenshots in the pull request. Cover behavior with widget tests that assert values, focus, navigation or semantics; the repository has no pixel-comparison tests.
* Use the flutter-ui skill when adding or restyling components or screens.
* CI's launch checks fail when the app logs a framework exception in its first 30 seconds, including the design system's report of a missing theme, so a debug build must start cleanly.

## Rust Tests

Use the rust-testing skill.

## Flutter Rust Bridge

After changing public `telepathy-core` members, use the frb-bindings skill.

## Test Quality Policy

- Tests must verify real behavior through the full stack where possible
- Test production paths only. Never add test-only production code, feature-gated test hooks, or runtime switches solely to make tests possible.
- Mocks are ONLY acceptable for external services (third-party APIs, email, payment providers)
- If you mock a database query or internal service, justify WHY in a code comment
- NEVER mock the thing you are testing
- Prefer integration-style tests over heavily mocked unit tests
- Fixtures must reflect realistic data, not minimal placeholders
- Include edge cases in fixture data (empty strings, unicode, boundary values)
- If a fixture represents a user, give it realistic attributes - not 'name="test" email="test@test.com"
- Test five scenarios per feature: happy path, validation errors, auth failures, downstream failures, edge cases
  For every test, ask: "If someone subtly breaks this feature, will THIS test actually fail?"
- For every test, ask: "Am I testing that the code works, or just that it runs without errors?"

### Anti-Patterns

- Write tests that import non-existent classes
- Claim tests pass without showing actual test output
- Mock internal code just to make tests easier to write
- Create fixtures with placeholder data like 'name="test"' or value=123
- Write tests that only verify "no exception was raised"

## API Design

Expose behavior, not mutable state.

* Avoid new `pub` fields.
* Use `pub(crate)` for construction-only state.
* Prefer constructors, builders, methods, traits, enums, and focused accessors.
* Apply the same rules to test harnesses and fixtures.
* Public fields are acceptable only for intentionally transparent, trivial DTOs, FFI types, or newtypes; document why.

Public fields bypass invariants and make later validation, lazy initialization, or representation changes breaking changes, including for generated Flutter bindings.
