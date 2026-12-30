use super::SharedTelepathy;
use crate::audio::FrameCapture;
use crate::frontend::Hub;
use crate::protocol::{Command, Envelope, Event};
use base64::Engine;
use serde_json::{Value, json};
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use telepathy_core::types::{Contact, IDENTITY_KEY_LENGTH_MESSAGE, PublicKey};

pub(super) enum CommandOutcome {
    AckOk,
    AckErr(String),
    Result(Value),
}

pub(super) async fn handle_command<H>(
    telepathy: &SharedTelepathy<H>,
    audio_frame_indices: Option<&FrameCapture>,
    hub: &Hub,
    envelope: Envelope,
) -> CommandOutcome
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let Envelope {
        id: command_id,
        cmd,
    } = envelope;
    match cmd {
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
        Command::StartManager => {
            telepathy.start_manager().await;
            CommandOutcome::AckOk
        }
        Command::RestartManager => match telepathy
            .restart_manager()
            .await
            .map_err(|error| error.to_string())
        {
            Ok(()) => CommandOutcome::AckOk,
            Err(err) => CommandOutcome::AckErr(err),
        },
        Command::Shutdown | Command::AudioTest => unreachable!("handled in the command loop"),
        Command::StartSession { contact_id } => match hub.contact_by_id(&contact_id).await {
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
        Command::StopSession { contact_id } => match hub.contact_by_id(&contact_id).await {
            Ok(contact) => {
                telepathy.stop_session(&contact).await;
                CommandOutcome::AckOk
            }
            Err(err) => CommandOutcome::AckErr(err),
        },
        Command::StartCall { contact_id } => match hub.contact_by_id(&contact_id).await {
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
        Command::JoinRoom {
            members,
            wait: false,
        } => {
            join_room_detached(telepathy, hub, command_id, members);
            CommandOutcome::AckOk
        }
        Command::JoinRoom {
            members,
            wait: true,
        } => match telepathy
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
        } => match hub.contact_by_id(&contact_id).await {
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
        Command::CancelJoin { request_id } => cancel_join(hub, request_id),
    }
}

/// Joins in the background. The outcome follows as an event, and `cancel_join` can end it.
fn join_room_detached<H>(
    telepathy: &SharedTelepathy<H>,
    hub: &Hub,
    request_id: String,
    members: Vec<String>,
) where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let telepathy = Arc::clone(telepathy);
    let events = hub.event_tx.clone();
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
}

/// A join that waits for a parked audio call is dropped at once. The call returns later, on
/// the core's device thread.
fn cancel_join(hub: &Hub, request_id: Option<String>) -> CommandOutcome {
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
    CommandOutcome::AckOk
}

fn parse_peer_id(peer_id: &str) -> std::result::Result<PublicKey, String> {
    peer_id
        .parse()
        .map_err(|_| format!("invalid peer_id: {peer_id}"))
}
