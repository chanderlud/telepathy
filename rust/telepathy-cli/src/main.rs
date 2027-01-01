//! A frontend driven by NDJSON over stdio. docs/CLI.md describes the protocol.
//! Diagnostics go to stderr, so that stdout stays machine-parseable.

// Rust 1.99 overflows the default limit of 128 while computing the layout of
// the deeply nested manager futures.
#![recursion_limit = "256"]

mod args;
mod audio;
mod frontend;
mod protocol;
mod runner;

use anyhow::Result;
use args::{parse_args, startup_failure};
use tracing_subscriber::EnvFilter;

/// A parked audio stall holds one of these threads until it is released, so leave room
/// for every stall kind at once.
const MAX_BLOCKING_THREADS: usize = 16;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                EnvFilter::new("telepathy_cli=info,telepathy_core=info,iroh=info")
            }),
        )
        .init();

    let args = parse_args(std::env::args().collect())?;
    let runtime = build_runtime(args.worker_threads)?;
    let result = runtime.block_on(runner::run(args.run));
    if result.is_err() {
        // Dropping the runtime would wait for a write to stdout that nobody reads.
        runtime.shutdown_background();
    }
    result
}

fn build_runtime(worker_threads: usize) -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .max_blocking_threads(MAX_BLOCKING_THREADS)
        .enable_all()
        .build()
        .map_err(|err| startup_failure(format!("failed to start the async runtime: {err}")))
}
