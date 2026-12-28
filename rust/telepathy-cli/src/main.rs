//! A frontend driven by NDJSON over stdio. docs/CLI.md describes the protocol.
//! Diagnostics go to stderr, so that stdout stays machine-parseable.

// Rust 1.99 overflows the default limit of 128 while computing the layout of
// the deeply nested manager futures.
#![recursion_limit = "256"]

mod callbacks;
mod commands;
mod events;
mod input;
mod output;
mod runner;
mod stalls;
mod test_audio;

use anyhow::{Result, anyhow};
use runner::RunOptions;
use serde_json::json;
use std::io::Write;
use tracing_subscriber::EnvFilter;

/// System tests run dozens of CLIs side by side, so a worker per core would use up the
/// container's thread budget.
const DEFAULT_WORKER_THREADS: usize = 2;
/// A parked audio stall holds one of these threads until it is released, so leave room
/// for every stall kind at once.
const MAX_BLOCKING_THREADS: usize = 16;

#[derive(Debug)]
struct CliArgs {
    run: RunOptions,
    worker_threads: usize,
}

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

fn parse_args(args: Vec<String>) -> Result<CliArgs> {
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
    let mut dns_endpoint = std::env::var("TELEPATHY_DNS_ENDPOINT").ok();
    let mut dns_origin_domain = std::env::var("TELEPATHY_DNS_ORIGIN_DOMAIN").ok();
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
            "--dns-endpoint" => {
                idx += 1;
                dns_endpoint = Some(
                    args.get(idx)
                        .cloned()
                        .ok_or_else(|| startup_failure("missing value for --dns-endpoint"))?,
                );
            }
            "--dns-origin-domain" => {
                idx += 1;
                dns_origin_domain = Some(
                    args.get(idx)
                        .cloned()
                        .ok_or_else(|| startup_failure("missing value for --dns-origin-domain"))?,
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
            dns_endpoint,
            dns_origin_domain,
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

fn startup_failure(message: impl Into<String>) -> anyhow::Error {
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
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvVarGuard {
        _lock: MutexGuard<'static, ()>,
        previous: Vec<EnvVarSnapshot>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: &str) -> Self {
            Self::with_vars(&[(key, Some(value))])
        }

        fn clear(key: &'static str) -> Self {
            Self::with_vars(&[(key, None)])
        }

        fn with_vars(vars: &[(&'static str, Option<&str>)]) -> Self {
            let lock = ENV_LOCK.lock().expect("env lock poisoned");
            let mut previous = Vec::with_capacity(vars.len());

            for (key, value) in vars {
                previous.push(EnvVarSnapshot {
                    key,
                    value: std::env::var(key).ok(),
                });

                // SAFETY: guarded by ENV_LOCK so only one test mutates process env at a time.
                unsafe {
                    match value {
                        Some(value) => std::env::set_var(key, value),
                        None => std::env::remove_var(key),
                    }
                }
            }

            Self {
                _lock: lock,
                previous,
            }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            // SAFETY: guarded by ENV_LOCK so only one test mutates process env at a time.
            unsafe {
                for snapshot in self.previous.iter().rev() {
                    match &snapshot.value {
                        Some(value) => std::env::set_var(snapshot.key, value),
                        None => std::env::remove_var(snapshot.key),
                    }
                }
            }
        }
    }

    struct EnvVarSnapshot {
        key: &'static str,
        value: Option<String>,
    }

    fn base_args() -> Vec<String> {
        vec!["telepathy-cli".to_string()]
    }

    #[test]
    fn missing_listen_port_flag_value_fails() {
        let _guard = EnvVarGuard::clear("TELEPATHY_LISTEN_PORT");
        let err = parse_args(vec![
            "telepathy-cli".to_string(),
            "--listen-port".to_string(),
        ])
        .expect_err("missing --listen-port value should fail");
        assert!(err.to_string().contains("missing value for --listen-port"));
    }

    #[test]
    fn invalid_listen_port_flag_value_fails() {
        let _guard = EnvVarGuard::clear("TELEPATHY_LISTEN_PORT");
        let err = parse_args(vec![
            "telepathy-cli".to_string(),
            "--listen-port".to_string(),
            "not-a-port".to_string(),
        ])
        .expect_err("invalid --listen-port value should fail");
        assert!(
            err.to_string()
                .contains("invalid value for --listen-port: not-a-port")
        );
    }

    #[test]
    fn invalid_listen_port_env_value_fails() {
        let _guard = EnvVarGuard::set("TELEPATHY_LISTEN_PORT", "not-a-port");
        let err = parse_args(base_args()).expect_err("invalid TELEPATHY_LISTEN_PORT should fail");
        assert!(
            err.to_string()
                .contains("invalid value for TELEPATHY_LISTEN_PORT: not-a-port")
        );
    }

    #[test]
    fn valid_listen_port_sources_apply() {
        let _guard = EnvVarGuard::set("TELEPATHY_LISTEN_PORT", "40142");
        let from_env = parse_args(base_args()).expect("valid env listen port should succeed");
        assert_eq!(from_env.run.listen_port, 40142);

        let from_flag = parse_args(vec![
            "telepathy-cli".to_string(),
            "--listen-port".to_string(),
            "7777".to_string(),
        ])
        .expect("valid flag listen port should succeed");
        assert_eq!(from_flag.run.listen_port, 7777);
    }

    #[test]
    fn test_audio_flags_are_independent_and_explicit() {
        let _guard = EnvVarGuard::clear("TELEPATHY_LISTEN_PORT");
        let defaults = parse_args(base_args()).unwrap();
        assert!(!defaults.run.system_test_audio);
        assert!(!defaults.run.capture_audio_frame_indices);

        let mock_audio = parse_args(vec![
            "telepathy-cli".to_string(),
            "--system-test-audio".to_string(),
        ])
        .unwrap();
        assert!(mock_audio.run.system_test_audio);
        assert!(!mock_audio.run.capture_audio_frame_indices);

        let capture_audio = parse_args(vec![
            "telepathy-cli".to_string(),
            "--capture-audio-frame-indices".to_string(),
        ])
        .unwrap();
        assert!(!capture_audio.run.system_test_audio);
        assert!(capture_audio.run.capture_audio_frame_indices);
    }

    #[test]
    fn worker_threads_default_env_and_flag_precedence() {
        let unset = EnvVarGuard::clear("TELEPATHY_CLI_WORKER_THREADS");
        assert_eq!(
            parse_args(base_args()).unwrap().worker_threads,
            DEFAULT_WORKER_THREADS
        );
        drop(unset);

        let _env = EnvVarGuard::set("TELEPATHY_CLI_WORKER_THREADS", "3");
        assert_eq!(parse_args(base_args()).unwrap().worker_threads, 3);
        let from_flag = parse_args(vec![
            "telepathy-cli".to_string(),
            "--worker-threads".to_string(),
            "1".to_string(),
        ])
        .unwrap();
        assert_eq!(from_flag.worker_threads, 1);
    }

    #[test]
    fn cli_runtime_has_the_configured_worker_budget() {
        let _env = EnvVarGuard::clear("TELEPATHY_CLI_WORKER_THREADS");
        let mut args = base_args();
        let default = parse_args(args.clone()).unwrap();
        assert_eq!(
            build_runtime(default.worker_threads)
                .unwrap()
                .metrics()
                .num_workers(),
            2,
            "the default CLI runtime keeps two workers"
        );

        args.extend(["--worker-threads".to_string(), "6".to_string()]);
        let wide = parse_args(args).unwrap();
        assert_eq!(
            build_runtime(wide.worker_threads)
                .unwrap()
                .metrics()
                .num_workers(),
            6,
            "the CLI runtime uses the requested worker count"
        );
    }

    #[test]
    fn worker_threads_must_be_a_positive_integer() {
        let unset = EnvVarGuard::clear("TELEPATHY_CLI_WORKER_THREADS");
        for value in ["0", "-2", "two", "", "１"] {
            let err = parse_args(vec![
                "telepathy-cli".to_string(),
                "--worker-threads".to_string(),
                value.to_string(),
            ])
            .err()
            .unwrap_or_else(|| panic!("--worker-threads {value:?} should fail"));
            assert!(
                err.to_string()
                    .contains(&format!("invalid value for --worker-threads: {value} ")),
                "unexpected error for {value:?}: {err}"
            );
        }
        let missing = parse_args(vec![
            "telepathy-cli".to_string(),
            "--worker-threads".to_string(),
        ])
        .expect_err("missing --worker-threads value should fail");
        assert!(
            missing
                .to_string()
                .contains("missing value for --worker-threads")
        );
        drop(unset);

        let _env = EnvVarGuard::set("TELEPATHY_CLI_WORKER_THREADS", "0");
        let err = parse_args(base_args()).expect_err("TELEPATHY_CLI_WORKER_THREADS=0 should fail");
        assert!(
            err.to_string()
                .contains("invalid value for TELEPATHY_CLI_WORKER_THREADS: 0")
        );
    }

    #[test]
    fn bind_address_flags_replace_the_addresses_of_the_environment() {
        let unset = EnvVarGuard::clear("TELEPATHY_BIND_ADDRESSES");
        assert_eq!(
            parse_args(base_args()).unwrap().run.bind_addresses,
            ["0.0.0.0"]
        );
        drop(unset);

        let _env = EnvVarGuard::set("TELEPATHY_BIND_ADDRESSES", " 127.0.0.1, ,10.0.0.7,");
        assert_eq!(
            parse_args(base_args()).unwrap().run.bind_addresses,
            ["127.0.0.1", "10.0.0.7"]
        );
        let from_flags = parse_args(vec![
            "telepathy-cli".to_string(),
            "--bind-address".to_string(),
            "::1".to_string(),
            "--bind-address".to_string(),
            "192.0.2.7".to_string(),
        ])
        .unwrap();
        assert_eq!(from_flags.run.bind_addresses, ["::1", "192.0.2.7"]);
    }

    #[test]
    fn missing_relay_url_flag_value_fails() {
        let _relay = EnvVarGuard::clear("TELEPATHY_RELAY_URL");
        let err = parse_args(vec!["telepathy-cli".to_string(), "--relay-url".to_string()])
            .expect_err("missing --relay-url value should fail");
        assert!(err.to_string().contains("missing value for --relay-url"));
    }

    #[test]
    fn discovery_flags_and_env_apply_with_flag_precedence() {
        let _discovery = EnvVarGuard::with_vars(&[
            ("TELEPATHY_RELAY_URL", Some("http://10.0.0.1:3340")),
            ("TELEPATHY_DNS_ENDPOINT", Some("10.0.0.1:5300")),
            ("TELEPATHY_DNS_ORIGIN_DOMAIN", Some("dns.iroh.test.")),
            ("TELEPATHY_PKARR_RELAY", Some("http://10.0.0.1:8080/pkarr")),
        ]);
        let from_env = parse_args(base_args()).expect("discovery env vars should succeed");
        assert_eq!(
            from_env.run.relay_url.as_deref(),
            Some("http://10.0.0.1:3340")
        );
        assert_eq!(from_env.run.dns_endpoint.as_deref(), Some("10.0.0.1:5300"));
        assert_eq!(
            from_env.run.dns_origin_domain.as_deref(),
            Some("dns.iroh.test.")
        );
        assert_eq!(
            from_env.run.pkarr_relay.as_deref(),
            Some("http://10.0.0.1:8080/pkarr")
        );

        let from_flags = parse_args(vec![
            "telepathy-cli".to_string(),
            "--relay-url".to_string(),
            "http://10.0.10.1:3340".to_string(),
            "--dns-endpoint".to_string(),
            "10.0.10.1:5300".to_string(),
            "--dns-origin-domain".to_string(),
            "dns.iroh.test.".to_string(),
            "--pkarr-relay".to_string(),
            "http://10.0.10.1:8080/pkarr".to_string(),
        ])
        .expect("discovery flags should succeed");
        assert_eq!(
            from_flags.run.relay_url.as_deref(),
            Some("http://10.0.10.1:3340")
        );
        assert_eq!(
            from_flags.run.dns_endpoint.as_deref(),
            Some("10.0.10.1:5300")
        );
        assert_eq!(
            from_flags.run.dns_origin_domain.as_deref(),
            Some("dns.iroh.test.")
        );
        assert_eq!(
            from_flags.run.pkarr_relay.as_deref(),
            Some("http://10.0.10.1:8080/pkarr")
        );
    }
}
