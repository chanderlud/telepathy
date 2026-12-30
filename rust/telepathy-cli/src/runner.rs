use crate::callbacks::Hub;
use crate::commands::{Command, Envelope};
use crate::events::Event;
use crate::input::{InputLine, MAX_LINE_LENGTH, read_line};
use crate::output::{OutputLine, spawn_writer};
use crate::stalls::StallingAudioHost;
use crate::test_audio::FrameCapture;
use anyhow::{Context, Result};
use base64::Engine;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::{
    AudioHost, CpalAudioHost, MockAudioHost, MockAudioInput, MockAudioOutput,
};
use telepathy_core::internal::TelepathyHandle;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{
    CodecConfig, Contact, DnsSettings, IDENTITY_KEY_LENGTH_MESSAGE, NetworkConfig, NetworkSettings,
    PublicKey,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};

const MAX_PARSE_LINE_LEN: usize = 240;
/// How long the remaining output gets after a second SIGINT.
const INTERRUPTED_OUTPUT_GRACE: Duration = Duration::from_secs(1);

type SharedTelepathy<H> = Arc<TelepathyHandle<StallingAudioHost<H>>>;

#[derive(Debug, Clone)]
pub struct RunOptions {
    pub listen_port: u16,
    pub bind_addresses: Vec<String>,
    pub relay_url: Option<String>,
    pub dns_endpoint: Option<String>,
    pub dns_origin_domain: Option<String>,
    pub pkarr_relay: Option<String>,
    pub system_test_audio: bool,
    pub capture_audio_frame_indices: bool,
}

enum CommandOutcome {
    AckOk,
    AckErr(String),
    Result(Value),
}

pub async fn run(opts: RunOptions) -> Result<()> {
    if opts.capture_audio_frame_indices {
        let (host, capture) = crate::test_audio::host();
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
        // Neither has an effect without the other.
        dns: opts
            .dns_endpoint
            .clone()
            .zip(opts.dns_origin_domain.clone())
            .map(|(endpoint, origin_domain)| DnsSettings {
                endpoint,
                origin_domain,
            }),
        pkarr_relay: opts.pkarr_relay.clone(),
    };
    let network_config = match NetworkConfig::new(network_settings) {
        Ok(config) => config,
        Err(err) => {
            let message = err.message;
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

fn spawn_event_forwarder(
    mut events: UnboundedReceiver<Event>,
    output_tx: UnboundedSender<OutputLine>,
) -> (oneshot::Sender<()>, JoinHandle<()>) {
    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                event = events.recv() => match event {
                    Some(event) => send_event(&output_tx, event),
                    None => break,
                },
                _ = &mut stop_rx => {
                    while let Ok(event) = events.try_recv() {
                        send_event(&output_tx, event);
                    }
                    break;
                }
            }
        }
    });
    (stop_tx, handle)
}

/// Reads stdin on a plain thread, because a pending tokio stdin read would hold the
/// runtime open after shutdown. The returned task holds an output sender until stdin
/// closes, so the caller aborts it on exit.
fn spawn_command_dispatcher(
    hub: Hub,
    output_tx: UnboundedSender<OutputLine>,
) -> (UnboundedReceiver<Envelope>, JoinHandle<()>) {
    let (line_tx, mut line_rx) = unbounded_channel::<std::io::Result<InputLine>>();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        while let Some(line) = read_line(&mut stdin, MAX_LINE_LENGTH).transpose() {
            let failed = line.is_err();
            if line_tx.send(line).is_err() || failed {
                break;
            }
        }
    });

    let (command_tx, command_rx) = unbounded_channel();
    let dispatcher = tokio::spawn(async move {
        while let Some(line) = line_rx.recv().await {
            let line = match line {
                Ok(InputLine::Text(line)) => line,
                Ok(InputLine::NotUtf8) => {
                    send_event(
                        &output_tx,
                        Event::Error {
                            id: None,
                            message: "invalid command: the line is not valid UTF-8".to_string(),
                        },
                    );
                    continue;
                }
                Ok(InputLine::TooLong) => {
                    send_event(
                        &output_tx,
                        Event::Error {
                            id: None,
                            message: format!(
                                "invalid command: the line is longer than {MAX_LINE_LENGTH} bytes"
                            ),
                        },
                    );
                    continue;
                }
                Err(err) => {
                    send_event(
                        &output_tx,
                        Event::Error {
                            id: None,
                            message: format!("stdin read error: {err}"),
                        },
                    );
                    break;
                }
            };
            let mut request_id = None;
            let envelope = serde_json::from_str::<Value>(&line).and_then(|value| {
                request_id = value.get("id").and_then(Value::as_str).map(str::to_owned);
                Envelope::from_json(value)
            });
            match envelope {
                Ok(envelope) if envelope.cmd.is_control() => {
                    let id = envelope.id.clone();
                    match handle_control(&hub, envelope.cmd).await {
                        Ok(()) => send_ack_ok(&output_tx, id),
                        Err(message) => send_ack_err(&output_tx, id, message),
                    }
                }
                Ok(envelope) => {
                    if command_tx.send(envelope).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    if let Some(id) = request_id {
                        send_ack_err(&output_tx, id, format!("invalid command: {err}"));
                    } else {
                        send_event(
                            &output_tx,
                            Event::Error {
                                id: None,
                                message: format!(
                                    "invalid command JSON: {}; line={}",
                                    err,
                                    truncate_line(&line)
                                ),
                            },
                        );
                    }
                }
            }
        }
        // The command loop only notices that stdin closed once its current command
        // returns, and that command may itself be parked on a stall.
        hub.stalls().release_all();
    });
    (command_rx, dispatcher)
}

async fn handle_control(hub: &Hub, command: Command) -> std::result::Result<(), String> {
    match command {
        Command::StallCallback { kind, contact_id } => {
            let contact = match contact_id {
                Some(_) if !kind.accepts_contact() => {
                    return Err(format!("stall kind {kind:?} does not take a contact_id"));
                }
                Some(contact_id) => Some(contact_by_id(hub, &contact_id).await?),
                None => None,
            };
            hub.stalls().arm(kind, contact);
            Ok(())
        }
        Command::ReleaseCallback { kind } => {
            if hub.stalls().release(kind) {
                Ok(())
            } else {
                Err(format!("no stall armed for {kind:?}"))
            }
        }
        Command::CrashAcceptPrompt { contact_id } => {
            if let Some(contact_id) = contact_id.as_deref() {
                contact_by_id(hub, contact_id).await?;
            }
            hub.stalls().arm_prompt_crash(contact_id);
            Ok(())
        }
        _ => Err("not a control command".to_string()),
    }
}

async fn handle_command<H>(
    shared: &SharedTelepathy<H>,
    audio_frame_indices: Option<&FrameCapture>,
    hub: &Hub,
    envelope: Envelope,
) -> CommandOutcome
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    if matches!(envelope.cmd, Command::StartManager) {
        shared.start_manager().await;
        return CommandOutcome::AckOk;
    }
    if let Command::JoinRoom {
        members,
        wait: false,
    } = envelope.cmd
    {
        let telepathy = Arc::clone(shared);
        let events = hub.event_tx.clone();
        let request_id = envelope.id;
        let joins = Arc::clone(&hub.detached_joins);
        // Hold the registry lock across the spawn so the task cannot finish
        // and deregister before it is registered.
        let mut registry = joins
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let task_joins = Arc::clone(&joins);
        let task_request_id = request_id.clone();
        let task = tokio::spawn(async move {
            let result = telepathy
                .join_room(members)
                .await
                .map_err(|error| error.to_string());
            task_joins
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&task_request_id);
            let _ = events.send(Event::JoinRoomResult {
                request_id: task_request_id,
                ok: result.is_ok(),
                error: result.err(),
            });
        });
        registry.insert(request_id, task.abort_handle());
        return CommandOutcome::AckOk;
    }
    if let Command::CancelJoin { request_id } = envelope.cmd {
        // A join that waits for a parked audio call is dropped at once. The call returns
        // later, on the core's device thread.
        let cancelled: Vec<_> = {
            let mut joins = hub
                .detached_joins
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match request_id {
                Some(id) => joins.remove(&id).into_iter().collect(),
                None => joins.drain().map(|(_, handle)| handle).collect(),
            }
        };
        if cancelled.is_empty() {
            return CommandOutcome::AckErr("no join_room in flight to cancel".to_string());
        }
        for handle in cancelled {
            handle.abort();
        }
        return CommandOutcome::AckOk;
    }

    let telepathy = shared;
    match envelope.cmd {
        Command::SetIdentity { key_b64, blocked } => {
            let decoded = match base64::engine::general_purpose::STANDARD.decode(key_b64) {
                Ok(value) => value,
                Err(err) => {
                    return CommandOutcome::AckErr(format!("invalid base64 identity: {err}"));
                }
            };

            let key: [u8; 32] = match decoded.try_into() {
                Ok(key) => key,
                Err(_) => {
                    return CommandOutcome::AckErr(IDENTITY_KEY_LENGTH_MESSAGE.to_string());
                }
            };
            let blocked = match blocked
                .iter()
                .map(|peer_id| parse_peer_id(peer_id))
                .collect()
            {
                Ok(blocked) => blocked,
                Err(error) => return CommandOutcome::AckErr(error),
            };
            match telepathy
                .set_identity(&key, Vec::new(), blocked)
                .await
                .map_err(|error| error.to_string())
            {
                Ok(()) => {
                    // Contacts passed with the identity would be dialed at every
                    // start. Here only start_session dials a contact.
                    for contact in hub.contacts.read().await.values() {
                        telepathy.update_contact(contact);
                    }
                    CommandOutcome::AckOk
                }
                Err(err) => CommandOutcome::AckErr(err),
            }
        }
        Command::AddContact {
            id,
            nickname,
            peer_id,
        } => match Contact::from_parts(id.clone(), nickname, peer_id, 0_f32) {
            Ok(contact) => {
                let mut contacts = hub.contacts.write().await;
                // The core knows a contact by its peer, so removing one of two IDs would
                // also remove the other one's contact.
                let known_as = contacts.iter().find(|(known_id, known)| {
                    **known_id != id && known.get_peer_id() == contact.get_peer_id()
                });
                if let Some((known_id, _)) = known_as {
                    return CommandOutcome::AckErr(format!(
                        "this peer is already the contact {known_id}"
                    ));
                }
                telepathy.update_contact(&contact);
                contacts.insert(id, contact);
                CommandOutcome::AckOk
            }
            Err(err) => CommandOutcome::AckErr(err.message),
        },
        Command::RemoveContact { id } => match hub.contacts.write().await.remove(&id) {
            Some(contact) => {
                telepathy.stop_session(&contact).await;
                CommandOutcome::AckOk
            }
            None => CommandOutcome::AckErr(format!("unknown contact_id: {id}")),
        },
        Command::BlockPeer { peer_id } => match parse_peer_id(&peer_id) {
            Ok(peer) => {
                hub.contacts
                    .write()
                    .await
                    .retain(|_, contact| contact.get_peer_id() != peer);
                telepathy.block_peer(peer).await;
                CommandOutcome::AckOk
            }
            Err(error) => CommandOutcome::AckErr(error),
        },
        Command::UnblockPeer { peer_id } => match parse_peer_id(&peer_id) {
            Ok(peer) => {
                telepathy.unblock_peer(peer);
                CommandOutcome::AckOk
            }
            Err(error) => CommandOutcome::AckErr(error),
        },
        Command::StartManager => unreachable!("handled before taking the read lock"),
        Command::RestartManager => match telepathy
            .restart_manager()
            .await
            .map_err(|error| error.to_string())
        {
            Ok(()) => CommandOutcome::AckOk,
            Err(err) => CommandOutcome::AckErr(err),
        },
        Command::Shutdown | Command::AudioTest => unreachable!("handled in the command loop"),
        Command::StartSession { contact_id } => match contact_by_id(hub, &contact_id).await {
            Ok(contact) => match telepathy
                .try_start_session(&contact)
                .await
                .map_err(|error| error.to_string())
            {
                Ok(()) => CommandOutcome::AckOk,
                Err(err) => CommandOutcome::AckErr(err),
            },
            Err(err) => CommandOutcome::AckErr(err),
        },
        Command::StopSession { contact_id } => match contact_by_id(hub, &contact_id).await {
            Ok(contact) => {
                telepathy.stop_session(&contact).await;
                CommandOutcome::AckOk
            }
            Err(err) => CommandOutcome::AckErr(err),
        },
        Command::StartCall { contact_id } => match contact_by_id(hub, &contact_id).await {
            Ok(contact) => match telepathy
                .start_call(&contact)
                .await
                .map_err(|error| error.to_string())
            {
                Ok(_) => CommandOutcome::AckOk,
                Err(err) => CommandOutcome::AckErr(err),
            },
            Err(err) => CommandOutcome::AckErr(err),
        },
        Command::EndCall => {
            telepathy.end_call().await;
            CommandOutcome::AckOk
        }
        Command::AcceptCall { request_id, accept } => {
            // The request_id of an accept_call_prompt is the core's prompt id.
            match request_id.parse::<u32>() {
                Ok(prompt_id) if telepathy.answer_call(prompt_id, accept) => CommandOutcome::AckOk,
                Ok(_) => CommandOutcome::AckErr("accept_call prompt already closed".to_string()),
                Err(_) => {
                    CommandOutcome::AckErr(format!("unknown accept_call request_id: {request_id}"))
                }
            }
        }
        Command::JoinRoom { members, .. } => match telepathy
            .join_room(members)
            .await
            .map_err(|error| error.to_string())
        {
            Ok(_) => CommandOutcome::AckOk,
            Err(err) => CommandOutcome::AckErr(err),
        },
        Command::SendChat {
            contact_id,
            text,
            attachments,
        } => match contact_by_id(hub, &contact_id).await {
            Ok(contact) => {
                let mut decoded = Vec::with_capacity(attachments.len());
                for attachment in attachments {
                    match base64::engine::general_purpose::STANDARD.decode(attachment.data_b64) {
                        Ok(data) => decoded.push((attachment.name, data)),
                        Err(err) => {
                            return CommandOutcome::AckErr(format!(
                                "invalid base64 attachment payload: {err}"
                            ));
                        }
                    }
                }

                let mut message = telepathy.build_chat(&contact, text, decoded);
                match telepathy
                    .send_chat(&mut message)
                    .await
                    .map_err(|error| error.to_string())
                {
                    Ok(()) => CommandOutcome::AckOk,
                    Err(err) => CommandOutcome::AckErr(err),
                }
            }
            Err(err) => CommandOutcome::AckErr(err),
        },
        Command::SetMuted { value } => {
            telepathy.set_muted(value);
            CommandOutcome::AckOk
        }
        Command::SetDeafened { value } => {
            telepathy.set_deafened(value);
            CommandOutcome::AckOk
        }
        Command::SetInputVolumeDb { value } => {
            telepathy.set_input_volume(value);
            CommandOutcome::AckOk
        }
        Command::SetOutputVolumeDb { value } => match telepathy
            .set_output_volume(value)
            .map_err(|error| error.to_string())
        {
            Ok(()) => CommandOutcome::AckOk,
            Err(err) => CommandOutcome::AckErr(err),
        },
        Command::SetRmsThresholdDb { value } => {
            telepathy.set_rms_threshold(value);
            CommandOutcome::AckOk
        }
        Command::SetDenoise { value } => {
            telepathy.set_denoise(value);
            CommandOutcome::AckOk
        }
        Command::SetEfficiencyMode { value } => {
            telepathy.set_efficiency_mode(value);
            CommandOutcome::AckOk
        }
        Command::SetPlayCustomRingtones { value } => {
            telepathy.set_play_custom_ringtones(value);
            CommandOutcome::AckOk
        }
        Command::SetCustomRingtone { data_b64 } => {
            let ringtone = match data_b64
                .map(|data| base64::engine::general_purpose::STANDARD.decode(data))
                .transpose()
            {
                Ok(ringtone) => ringtone,
                Err(err) => {
                    return CommandOutcome::AckErr(format!("invalid base64 ringtone: {err}"));
                }
            };
            match telepathy
                .set_custom_ringtone(ringtone)
                .map_err(|error| error.to_string())
            {
                Ok(()) => CommandOutcome::AckOk,
                Err(err) => CommandOutcome::AckErr(err),
            }
        }
        Command::SetInputDevice { id } => {
            telepathy.set_input_device(id).await;
            CommandOutcome::AckOk
        }
        Command::SetOutputDevice { id } => {
            telepathy.set_output_device(id).await;
            CommandOutcome::AckOk
        }
        Command::DrainAudioFrameIndices => match audio_frame_indices {
            Some(capture) => CommandOutcome::Result(json!({ "indices": capture.drain() })),
            None => CommandOutcome::AckErr(
                "drain_audio_frame_indices requires --capture-audio-frame-indices".to_string(),
            ),
        },
        Command::ListDevices => CommandOutcome::Result(json!({
            "supported": false,
            "reason": "the CLI does not report audio devices"
        })),
        Command::StallCallback { .. }
        | Command::ReleaseCallback { .. }
        | Command::CrashAcceptPrompt { .. } => {
            CommandOutcome::AckErr("control commands are handled by the dispatcher".to_string())
        }
        Command::CancelJoin { .. } => unreachable!("handled before taking the read lock"),
    }
}

async fn contact_by_id(hub: &Hub, contact_id: &str) -> std::result::Result<Contact, String> {
    let guard = hub.contacts.read().await;
    guard
        .get(contact_id)
        .cloned()
        .ok_or_else(|| format!("unknown contact_id: {contact_id}"))
}

fn parse_peer_id(peer_id: &str) -> std::result::Result<PublicKey, String> {
    peer_id
        .parse()
        .map_err(|_| format!("invalid peer_id: {peer_id}"))
}

fn send_ack_ok(tx: &tokio::sync::mpsc::UnboundedSender<OutputLine>, id: String) {
    let _ = tx.send(OutputLine::Ack {
        id,
        ok: true,
        error: None,
    });
}

fn send_ack_err(tx: &tokio::sync::mpsc::UnboundedSender<OutputLine>, id: String, error: String) {
    let _ = tx.send(OutputLine::Ack {
        id,
        ok: false,
        error: Some(error),
    });
}

fn send_result(
    tx: &tokio::sync::mpsc::UnboundedSender<OutputLine>,
    id: String,
    data: serde_json::Value,
) {
    let _ = tx.send(OutputLine::Result { id, data });
}

fn send_event(tx: &tokio::sync::mpsc::UnboundedSender<OutputLine>, event: Event) {
    let _ = tx.send(OutputLine::Event { event });
}

fn truncate_line(line: &str) -> String {
    if line.chars().count() <= MAX_PARSE_LINE_LEN {
        return line.to_string();
    }
    let truncated: String = line.chars().take(MAX_PARSE_LINE_LEN).collect();
    format!("{truncated}...")
}

#[cfg(test)]
mod tests;
