mod task;
mod transitions;

use crate::engine::call::slot::EndNotice;
use crate::engine::session::SessionState;
use crate::engine::video::VideoSessions;
use std::sync::Arc;
use tokio::sync::mpsc::unbounded_channel;

const OFFER: u64 = 0x0ff3_0000_0000_0001;

fn notice() -> EndNotice {
    ("Björk is not available".into(), true)
}

fn session() -> Arc<SessionState> {
    Arc::new(SessionState::new(VideoSessions::new(
        String::new(),
        unbounded_channel().0,
    )))
}
