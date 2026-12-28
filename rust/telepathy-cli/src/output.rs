use crate::events::Event;
use serde::Serialize;
use serde_json::Value;
use tokio::io::{self, AsyncWriteExt};
use tokio::sync::mpsc::UnboundedReceiver;

const UNSERIALIZABLE_LINE: &str =
    r#"{"kind":"event","type":"error","id":null,"message":"failed to serialize output"}"#;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputLine {
    Ack {
        id: String,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Result {
        id: String,
        data: Value,
    },
    Event {
        #[serde(flatten)]
        event: Event,
    },
}

/// Writes each line to stdout. The task ends with the first write that fails, and the
/// lines behind it are dropped.
pub fn spawn_writer(
    mut rx: UnboundedReceiver<OutputLine>,
) -> tokio::task::JoinHandle<io::Result<()>> {
    tokio::spawn(async move {
        let mut stdout = io::stdout();
        while let Some(line) = rx.recv().await {
            let json =
                serde_json::to_string(&line).unwrap_or_else(|_| UNSERIALIZABLE_LINE.to_string());
            stdout.write_all(json.as_bytes()).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
        }
        Ok(())
    })
}
