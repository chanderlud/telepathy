//! Process-level tests of `telepathy-cli`: the NDJSON command contract the
//! system-test harness drives, how the process stops, and its thread budget.

mod commands;
mod harness;
mod runtime_threads;
mod shutdown;
