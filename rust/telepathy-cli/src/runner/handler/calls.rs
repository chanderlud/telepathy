//! Sessions, calls and chat with one contact.

use crate::frontend::Hub;
use crate::protocol::ChatAttachment;
use crate::runner::SharedTelepathy;
use base64::Engine;
use telepathy_audio::devices::AudioHost;

pub(super) async fn start_session<H>(
    telepathy: &SharedTelepathy<H>,
    hub: &Hub,
    contact_id: String,
) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let contact = hub.contact_by_id(&contact_id).await?;
    telepathy
        .try_start_session(&contact)
        .await
        .map_err(|error| error.to_string())
}

pub(super) async fn stop_session<H>(
    telepathy: &SharedTelepathy<H>,
    hub: &Hub,
    contact_id: String,
) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let contact = hub.contact_by_id(&contact_id).await?;
    telepathy.stop_session(&contact).await;
    Ok(())
}

pub(super) async fn start_call<H>(
    telepathy: &SharedTelepathy<H>,
    hub: &Hub,
    contact_id: String,
) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let contact = hub.contact_by_id(&contact_id).await?;
    telepathy
        .start_call(&contact)
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}

pub(super) fn accept_call<H>(
    telepathy: &SharedTelepathy<H>,
    request_id: String,
    accept: bool,
) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    // The request_id of an accept_call_prompt is the core's prompt id.
    match request_id.parse::<u32>() {
        Ok(prompt_id) if telepathy.answer_call(prompt_id, accept) => Ok(()),
        Ok(_) => Err("accept_call prompt already closed".to_string()),
        Err(_) => Err(format!("unknown accept_call request_id: {request_id}")),
    }
}

pub(super) async fn send_chat<H>(
    telepathy: &SharedTelepathy<H>,
    hub: &Hub,
    contact_id: String,
    text: String,
    attachments: Vec<ChatAttachment>,
) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let contact = hub.contact_by_id(&contact_id).await?;
    let mut decoded = Vec::with_capacity(attachments.len());
    for attachment in attachments {
        let data = base64::engine::general_purpose::STANDARD
            .decode(attachment.data_b64)
            .map_err(|err| format!("invalid base64 attachment payload: {err}"))?;
        decoded.push((attachment.name, data));
    }

    let mut message = telepathy.build_chat(&contact, text, decoded);
    telepathy
        .send_chat(&mut message)
        .await
        .map_err(|error| error.to_string())
}
