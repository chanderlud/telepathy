//! Runs the core and answers the commands from stdin.

mod dispatcher;
mod handler;
mod replies;

use crate::audio::{FrameCapture, StallingAudioHost, capturing_host};
use crate::frontend::Hub;
use crate::protocol::{Command, Event, spawn_writer};
use anyhow::{Context, Result};
use dispatcher::spawn_command_dispatcher;
use handler::{CommandOutcome, handle_command};
use replies::{send_ack_err, send_ack_ok, send_event, send_result, spawn_event_forwarder};
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::{
    AudioHost, CpalAudioHost, MockAudioHost, MockAudioInput, MockAudioOutput,
};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{CodecConfig, NetworkConfig, NetworkSettings, NetworkSettingsField};
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::JoinSet;

/// How long the remaining output gets after a second SIGINT.
const INTERRUPTED_OUTPUT_GRACE: Duration = Duration::from_secs(1);

type SharedTelepathy<H> = Arc<TelepathyHandle<StallingAudioHost<H>>>;

#[derive(Debug, Clone)]
pub struct RunOptions {
    pub listen_port: u16,
    pub bind_addresses: Vec<String>,
    pub relay_url: Option<String>,
    pub pkarr_relay: Option<String>,
    pub system_test_audio: bool,
    pub capture_audio_frame_indices: bool,
}

pub async fn run(opts: RunOptions) -> Result<()> {
    if opts.capture_audio_frame_indices {
        let (host, capture) = capturing_host();
        run_with_host(opts, host, Some(capture)).await
    } else if opts.system_test_audio {
        run_with_host(
            opts,
            MockAudioHost::<MockAudioInput, MockAudioOutput>::default(),
            None,
        )
        .await
    } else {
        run_with_host(opts, CpalAudioHost::default(), None).await
    }
}

async fn run_with_host<H>(
    opts: RunOptions,
    audio_host: H,
    audio_frame_indices: Option<FrameCapture>,
) -> Result<()>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let (event_tx, event_rx) = unbounded_channel();
    let (output_tx, output_rx) = unbounded_channel();
    let mut writer = spawn_writer(output_rx);
    let hub = Hub::new(event_tx);

    let network_settings = NetworkSettings {
        listen_port: opts.listen_port,
        bind_addresses: opts.bind_addresses.clone(),
        relays: opts.relay_url.clone().map(|url| vec![url]),
        pkarr_relay: opts.pkarr_relay.clone(),
    };
    let network_config = match NetworkConfig::new(network_settings) {
        Ok(config) => config,
        Err(err) => {
            let setting = match err.field {
                Some(NetworkSettingsField::BindAddresses) => "bind address: ",
                Some(NetworkSettingsField::Relays) => "relay URL: ",
                Some(NetworkSettingsField::PkarrRelay) => "PKARR URL: ",
                None => "",
            };
            let message = format!("{setting}{}", err.message);
            send_event(
                &output_tx,
                Event::Error {
                    id: None,
                    message: message.clone(),
                },
            );
            drop(output_tx);
            let _ = writer.await;
            return Err(anyhow::anyhow!(message)).context("failed to build network config");
        }
    };
    let codec_config = CodecConfig::new(true, true, 5.0);
    let video_config = telepathy_core::types::ScreenshareConfig::default();
    let telepathy: SharedTelepathy<H> = Arc::new(TelepathyHandle::new(
        StallingAudioHost::new(audio_host, hub.stalls().clone()),
        &network_config,
        &video_config,
        &Overlay::default(),
        &codec_config,
        hub.event_handler(),
    ));

    // Forwarded apart from the command loop, so that events of a running command are
    // visible immediately.
    let (forwarder_stop, forwarder) = spawn_event_forwarder(event_rx, output_tx.clone());

    send_event(
        &output_tx,
        Event::Ready {
            version: env!("CARGO_PKG_VERSION").to_string(),
        },
    );

    let (mut commands, dispatcher) = spawn_command_dispatcher(hub.clone(), output_tx.clone());
    let mut audio_tests = JoinSet::new();
    let mut closed_output = None;
    // Kept across the waits below, so that a SIGINT between two of them is not lost.
    let mut interrupted = std::pin::pin!(tokio::signal::ctrl_c());
    let mut interrupted_twice = false;
    let stopped_early = tokio::select! {
        // Keep polling SIGINT through command execution and shutdown.
        sig = &mut interrupted => {
            interrupted.set(tokio::signal::ctrl_c());
            sig.is_ok()
        }
        // The writer only ends this early when stdout is closed. Nobody can read a
        // reply then, so stop as for SIGINT.
        written = &mut writer => {
            closed_output = Some(written);
            true
        }
        _ = async {
            loop {
                let envelope = tokio::select! {
                    envelope = commands.recv() => envelope,
                    _ = audio_tests.join_next(), if !audio_tests.is_empty() => continue,
                };
                let Some(envelope) = envelope else {
                    // stdin closed or failed. Unpark the frontend before shutdown.
                    hub.stalls().release_all();
                    telepathy.shutdown().await;
                    break;
                };
                match envelope.cmd {
                    Command::Shutdown => {
                        // Stalls stay armed: shutdown must complete with a
                        // stalled frontend.
                            telepathy.shutdown().await;
                        send_ack_ok(&output_tx, envelope.id);
                        break;
                    }
                    Command::AudioTest => {
                        let telepathy = Arc::clone(&telepathy);
                        // Must run before the next command is handled, so that an end_call
                        // right behind it stops the test.
                        let test = telepathy.audio_test();
                        let events = hub.event_tx.clone();
                        let request_id = envelope.id;
                        send_ack_ok(&output_tx, request_id.clone());
                        audio_tests.spawn(async move {
                            let result = test.await.map_err(|error| error.to_string());
                            drop(telepathy);
                            let _ = events.send(Event::AudioTestResult {
                                request_id,
                                ok: result.is_ok(),
                                error: result.err(),
                            });
                        });
                    }
                    _ => {
                        let id = envelope.id.clone();
                        match handle_command(&telepathy, audio_frame_indices.as_ref(), &hub, envelope).await {
                            CommandOutcome::AckOk => send_ack_ok(&output_tx, id),
                            CommandOutcome::AckErr(message) => send_ack_err(&output_tx, id, message),
                            CommandOutcome::Result(data) => send_result(&output_tx, id, data),
                        }
                    }
                }
            }
        } => false,
    };
    if stopped_early {
        // The running command was dropped, and it can be a shutdown that a stall pinned.
        // Shutdown is cancel-safe, so run it again to send peers a goodbye. Another
        // SIGINT exits without waiting for it.
        hub.stalls().release_all();
        audio_tests.abort_all();
        tokio::select! {
            _ = async { telepathy.shutdown().await } => {}
            _ = &mut interrupted => interrupted_twice = true,
        }
    }

    // The dispatcher holds an output sender until stdin closes, which would keep the
    // writer alive after a shutdown. Stopping it first also means that no
    // stall_callback can re-arm a stall after the release below.
    dispatcher.abort();
    let _ = dispatcher.await;
    // Unpark anything still stalled so blocked audio host calls cannot hold
    // runtime worker threads past exit.
    hub.stalls().release_all();
    audio_tests.shutdown().await;
    let _ = forwarder_stop.send(());
    let _ = forwarder.await;
    drop(telepathy);
    drop(hub);
    drop(output_tx);
    // A slow reader gets every line, however long it takes. Only the user can tell that
    // nobody is reading.
    let give_up = async {
        if interrupted_twice {
            tokio::time::sleep(INTERRUPTED_OUTPUT_GRACE).await;
        } else if interrupted.await.is_err() {
            // SIGINT cannot be received.
            std::future::pending::<()>().await;
        }
    };
    let written = match closed_output {
        Some(written) => written,
        None => tokio::select! {
            written = &mut writer => written,
            _ = give_up => anyhow::bail!("interrupted before all output was written"),
        },
    };
    match written {
        Ok(Err(error)) => Err(error).context("failed to write to stdout"),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
