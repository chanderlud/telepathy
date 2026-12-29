# Findings

Investigated but not yet fixed problems. Each finding records where the defect
is, its mechanism, the interleaving or input that triggers it, a reproduction
that fails until the fix lands, and the suggested fix direction.

This is the counterpart of [`docs/solutions/`](../solutions/), which documents
problems that are already solved. When a finding is fixed:

- keep its reproduction as the regression test and make sure it is green;
- cut the comment on that test to what the test now guards, because the
  mechanism and interleaving are recorded here;
- document the fix under `docs/solutions/` with a link back to the finding;
- update the finding's status row, or replace the finding with a link to its
  solution once that doc exists.

A finding is marked *suspected* when the mechanism is verified by reading but
no deterministic reproduction could be written. Such an entry says what
blocked the reproduction so the next attempt can start there.

## Investigations

| Folder | Subject | State |
|---|---|---|
| [`2026-12-01-core-race-hunt/`](2026-12-01-core-race-hunt/README.md) | Race conditions and other concurrency bugs in the `telepathy-core` networking code | 14 confirmed and fixed; 5 suspected confirmed and fixed; video_transport-1…4 open; reproductions kept as green regression tests |
| [`2026-12-18-network-race-audit/`](2026-12-18-network-race-audit/README.md) | Networking races and other bugs in the core, the Flutter app, `telepathy-cli` and the system-test harness, found the day the core actors refactor merged | 19 root causes confirmed (24 IDs), all fixed by the nine-phase [fix plan](../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md); their reproductions stay as green regression tests, except three the plan retired; 9 suspected, 1 more confirmed and fixed and 1 confirmed and left as it is on 2026-12-27, 1 withdrawn on review |
| [`2026-12-19-security-audit/`](2026-12-19-security-audit/README.md) | Security audit of protocol handling, decoders, file and log sinks, identity storage, the web app and the build at `21d7caa0` | 50 fixed and one fixed in part by the [fix plan](../plans/2026-12-22-001-fix-security-audit-findings-plan.md), 4 closed without a change, SEC-038 still needs validation |
| [`2026-12-27-mutation-stress-campaign/`](2026-12-27-mutation-stress-campaign/README.md) | Mutation and stress testing of every component that is not generated, at `a485f97b` | 158 bugs, 153 fixed. Open are MS-AUDIO-14 ([#218](https://github.com/chanderlud/telepathy/issues/218)), MS-TOOLING-55 ([#195](https://github.com/chanderlud/telepathy/issues/195)), MS-CALLS-25, MS-AUDIO-20 and MS-FLUTTER-81 |
