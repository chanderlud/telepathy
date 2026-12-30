# Testing

A test should fail when someone subtly breaks the feature it covers, so it has to run real behavior and assert on the outcome.

## What to test

- Exercise production paths through as much of the stack as practical. Prefer an integration-style test to a heavily mocked unit test.
- Cover the normal case and each way the feature can fail: invalid input, failures in what it depends on, and its edge cases.
- Assert on results. Checking only that nothing threw proves nothing.
- Use realistic fixtures. People get realistic names, and data includes empty strings, Unicode and boundary values.

## Keep tests out of production code

- Don't add test-only production code, feature-gated hooks or runtime switches to make a test possible. Configure production code through its public configuration.
- Cargo features such as `integration-testing` may pull in test-only dependencies and gate files under `tests/`. Keep test-specific `cfg` branches out of `src/`.
- Fixtures and test doubles live with the tests that use them. [code-layout.md](code-layout.md) says where the tests themselves go.
- Mock only external services, such as third-party APIs, and never the code under test. If an internal mock is unavoidable, explain why in a code comment.

## Never pin file contents

Never write a test that reads a doc, source file, script, workflow, config file or test scenario from this repository and asserts on its contents. This covers `include_str!`, `readAsStringSync`, `read_text`, parsing the file first, and grepping it.

- Run the code and assert on what it does. Write an expected wire format as a value inside the test.
- When two places must agree, have both use one typed definition so that a mismatch fails to compile.
- When nothing can run the file, add no test for it. Keeping docs accurate is a review task.

Two kinds of file access are fine:

- Loading files the code under test takes as input, such as assets, codec samples and the scenarios the system tests run.
- A lint that bans a pattern across the whole codebase, such as `test/architecture/design_system_test.dart`. It must not require any particular file to contain particular text.

## Reporting

When you report that tests pass, include the test output.
