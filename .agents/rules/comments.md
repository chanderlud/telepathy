# Comments

Applies to comments, doc comments and docstrings in code, tests, scripts, workflows and test scenarios.

Write a comment only where a competent reader would otherwise get the code wrong. Most code needs none, and most comments need one or two lines. Before keeping one, name the mistake it prevents.

## Worth a comment

- Why the code does something surprising, such as an ordering or locking constraint, a race, cancellation, a real-time audio limit, a platform quirk, wire compatibility or a security reason.
- What a caller must know and cannot see in the signature, such as units, ranges, what `None` selects, and whether a call blocks. A type or function that other files use can also have a one-sentence summary.
- In a test, the interleaving or trap that makes the setup necessary, when the name and code don't show it.
- `SAFETY:` comments, licences, attribution and tool directives.

## What goes elsewhere

| Text | Where it belongs |
| --- | --- |
| What the name, signature or next line already says, including `# Arguments` and `# Returns` lists, numbered steps and a module's table of contents | Nowhere |
| How a bug happened, what the code did before, CI runs, review or plan history, measurements | The commit or pull request, and `docs/findings/` or `docs/solutions/` for a write-up. The comment can give the finding's ID or link |
| How another module works | That module. A copy goes stale when the module changes |
| A reason that applies in several places | The item that owns the behavior, once |
| Tutorials and usage examples | The README or `docs/`. A crate's main entry point can keep one short example |
| Code that is commented out | Git history |

## Length

A comment over four lines is usually a document in the wrong place, or a sign that the code should be simpler. Keep a longer one only when every sentence prevents a specific mistake. Don't get under four with longer lines or by splitting the block.

## Keep comments true

Correct or delete the comments that describe behavior you change, including those on its callers and tests. When you fix a finding, cut the comment on its reproduction to what the test now guards. Text such as "fails on current code" is false once the fix lands.
