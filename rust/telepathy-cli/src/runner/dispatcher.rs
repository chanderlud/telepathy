use super::replies::{send_ack_err, send_ack_ok, send_event};
use crate::frontend::Hub;
use crate::protocol::{
    Command, Envelope, Event, InputLine, MAX_LINE_LENGTH, OutputLine, read_line,
};
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;

const MAX_PARSE_LINE_LEN: usize = 240;

/// Reads stdin on a plain thread, because a pending tokio stdin read would hold the
/// runtime open after shutdown. The returned task holds an output sender until stdin
/// closes, so the caller aborts it on exit.
pub(super) fn spawn_command_dispatcher(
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
                Some(contact_id) => Some(hub.contact_by_id(&contact_id).await?),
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
                hub.contact_by_id(contact_id).await?;
            }
            hub.stalls().arm_prompt_crash(contact_id);
            Ok(())
        }
        _ => Err("not a control command".to_string()),
    }
}

fn truncate_line(line: &str) -> String {
    if line.chars().count() <= MAX_PARSE_LINE_LEN {
        return line.to_string();
    }
    let truncated: String = line.chars().take(MAX_PARSE_LINE_LEN).collect();
    format!("{truncated}...")
}

#[cfg(test)]
mod tests {
    use super::{MAX_PARSE_LINE_LEN, truncate_line};

    #[test]
    fn echo_of_a_refused_line_is_cut_after_the_limit_in_characters() {
        let at_limit = "é".repeat(MAX_PARSE_LINE_LEN);
        assert_eq!(truncate_line(&at_limit), at_limit);
        assert_eq!(truncate_line("{\"id\": 7}"), "{\"id\": 7}");

        let over_limit = format!("{at_limit}tail");
        assert_eq!(truncate_line(&over_limit), format!("{at_limit}..."));
    }
}
