use super::{DEFAULT_WORKER_THREADS, parse_args};
use crate::build_runtime;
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
        ("TELEPATHY_PKARR_RELAY", Some("http://10.0.0.1:8080/pkarr")),
    ]);
    let from_env = parse_args(base_args()).expect("discovery env vars should succeed");
    assert_eq!(
        from_env.run.relay_url.as_deref(),
        Some("http://10.0.0.1:3340")
    );
    assert_eq!(
        from_env.run.pkarr_relay.as_deref(),
        Some("http://10.0.0.1:8080/pkarr")
    );

    let from_flags = parse_args(vec![
        "telepathy-cli".to_string(),
        "--relay-url".to_string(),
        "http://10.0.10.1:3340".to_string(),
        "--pkarr-relay".to_string(),
        "http://10.0.10.1:8080/pkarr".to_string(),
    ])
    .expect("discovery flags should succeed");
    assert_eq!(
        from_flags.run.relay_url.as_deref(),
        Some("http://10.0.10.1:3340")
    );
    assert_eq!(
        from_flags.run.pkarr_relay.as_deref(),
        Some("http://10.0.10.1:8080/pkarr")
    );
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
