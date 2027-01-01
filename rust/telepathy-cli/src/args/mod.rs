//! The command line and the environment that configure a run.

use crate::runner::RunOptions;
use anyhow::{Result, anyhow};
use serde_json::json;
use std::io::Write;

/// System tests run dozens of CLIs side by side, so a worker per core would use up the
/// container's thread budget.
const DEFAULT_WORKER_THREADS: usize = 2;

#[derive(Debug)]
pub struct CliArgs {
    pub run: RunOptions,
    pub worker_threads: usize,
}

pub fn parse_args(args: Vec<String>) -> Result<CliArgs> {
    let mut listen_port = listen_port_from_env()?;
    let mut worker_threads = match std::env::var("TELEPATHY_CLI_WORKER_THREADS") {
        Ok(raw) => parse_worker_threads(&raw, "TELEPATHY_CLI_WORKER_THREADS")?,
        Err(_) => DEFAULT_WORKER_THREADS,
    };
    let mut bind_addresses: Vec<String> = std::env::var("TELEPATHY_BIND_ADDRESSES")
        .ok()
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut bind_address_flags: Vec<String> = Vec::new();
    let mut relay_url = std::env::var("TELEPATHY_RELAY_URL").ok();
    let mut pkarr_relay = std::env::var("TELEPATHY_PKARR_RELAY").ok();
    let mut system_test_audio = false;
    let mut capture_audio_frame_indices = false;

    let mut idx = 1usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "--listen-port" => {
                idx += 1;
                let value = args
                    .get(idx)
                    .cloned()
                    .ok_or_else(|| startup_failure("missing value for --listen-port"))?;
                listen_port = parse_listen_port(&value, "--listen-port")?;
            }
            "--worker-threads" => {
                idx += 1;
                let value = args
                    .get(idx)
                    .cloned()
                    .ok_or_else(|| startup_failure("missing value for --worker-threads"))?;
                worker_threads = parse_worker_threads(&value, "--worker-threads")?;
            }
            "--bind-address" => {
                idx += 1;
                let value = args
                    .get(idx)
                    .cloned()
                    .ok_or_else(|| startup_failure("missing value for --bind-address"))?;
                bind_address_flags.push(value);
            }
            "--relay-url" => {
                idx += 1;
                relay_url = Some(
                    args.get(idx)
                        .cloned()
                        .ok_or_else(|| startup_failure("missing value for --relay-url"))?,
                );
            }
            "--pkarr-relay" => {
                idx += 1;
                pkarr_relay = Some(
                    args.get(idx)
                        .cloned()
                        .ok_or_else(|| startup_failure("missing value for --pkarr-relay"))?,
                );
            }
            "--system-test-audio" => system_test_audio = true,
            "--capture-audio-frame-indices" => capture_audio_frame_indices = true,
            other => {
                return Err(startup_failure(format!("unknown argument: {other}")));
            }
        }
        idx += 1;
    }
    if !bind_address_flags.is_empty() {
        bind_addresses = bind_address_flags;
    }
    if bind_addresses.is_empty() {
        bind_addresses.push("0.0.0.0".to_string());
    }

    Ok(CliArgs {
        run: RunOptions {
            listen_port,
            bind_addresses,
            relay_url,
            pkarr_relay,
            system_test_audio,
            capture_audio_frame_indices,
        },
        worker_threads,
    })
}

fn listen_port_from_env() -> Result<u16> {
    match std::env::var("TELEPATHY_LISTEN_PORT") {
        Ok(raw) => parse_listen_port(&raw, "TELEPATHY_LISTEN_PORT"),
        Err(_) => Ok(0),
    }
}

fn parse_listen_port(value: &str, source: &str) -> Result<u16> {
    value
        .parse::<u16>()
        .map_err(|_| startup_failure(format!("invalid value for {source}: {value}")))
}

fn parse_worker_threads(value: &str, source: &str) -> Result<usize> {
    match value.parse::<usize>() {
        Ok(threads) if threads > 0 => Ok(threads),
        _ => Err(startup_failure(format!(
            "invalid value for {source}: {value} (expected a positive integer)"
        ))),
    }
}

pub fn startup_failure(message: impl Into<String>) -> anyhow::Error {
    let message = message.into();
    print_startup_error(&message);
    anyhow!(message)
}

fn print_startup_error(message: &str) {
    // println! panics when stdout is closed, which would replace the failure's exit code.
    let _ = writeln!(
        std::io::stdout(),
        "{}",
        json!({
            "kind": "event",
            "type": "error",
            "id": null,
            "message": message
        })
    );
}

#[cfg(test)]
mod tests;
