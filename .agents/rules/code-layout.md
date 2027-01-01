# Code layout

Applies when you add code to a file, and when you add, split, move, rename or review a file or module. It covers Rust, Dart and Python, in production code and tests.

Files here grew to thousands of lines one reasonable addition at a time, and no single diff looked wrong. So look at the file and folder that your change leaves behind, and split them in the same pull request when they no longer have one subject.

## Check

```sh
python3 .github/scripts/check_layout.py [<path>...]
```

CI runs it. The limits are constants at its top. They mark where a file has certainly gone wrong, so most files should stay far below them. When a change goes over one, split the file. Don't raise a limit or add an exception to get a change through.

## Files and folders

- Give a file one subject and name it for that subject, so that somebody who looks for the code can guess the path. If the name needs "and", or fits half the project, such as `utils`, `helpers`, `common`, `internal` or `misc`, the file holds several subjects or a wrong one.
- Split by what the code is about, such as offers, prompts and hang-ups. A split into types and functions, or into part one and part two, leaves readers with both files open.
- When a folder fills up, move files that belong together into a subfolder with its own name.
- Leave a small file alone. A folder of ten-line files is as hard to read as one long file.

## Rust modules

- A module with children is a folder with a `mod.rs`, never `name.rs` beside `name/`. Clippy checks this.
- `mod.rs` shows what the module offers: its `mod` lines, the re-exports, and the main type if there is one. Keep the children private and re-export what others use, so that a later split changes no caller.
- A type whose `impl` is too long for one file can have one `impl` block in each of several child modules, divided by subject. A child sees the private fields of its parent, so nothing needs a wider visibility. Before that, check whether a part of its state and methods is a type of its own.
- Public modules of `telepathy-core` outside `engine` name the generated Dart files. Regenerate the bindings after moving them, with the `frb-bindings` skill.

## Tests

Put a test in the first of these places that can hold it:

1. The crate's integration tests, if the behavior is visible through the public API.
2. A `tests.rs` beside the code, or a `tests/` folder with one file for each subject, for code that the public API cannot reach.
3. An inline `mod tests`, for a few short tests of the functions in that file.

Test doubles and fixtures live with the tests, in a file named for what they stand in for. They never get a module of their own in production code. In Dart and Python, the folders under `test/` and `system-tests/` mirror the code they test.

## Moving code

- Move first and change later, in separate commits. A reviewer can check a pure move by comparing it, and cannot when it also edits.
- Compare the list of test names before and after, because a `mod` line that is missing drops its tests without an error.
- Check what other platforms compile. An import that only one platform uses is an error in CI on the others.
- Correct the paths in `docs/solutions/`, the skills and the comments that name the old file.
