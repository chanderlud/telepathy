use super::{DirectoryState, Turn};
use futures_util::StreamExt;
use tokio::select;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// The directory task. The iteration spawns it before preload and joins it
/// after its workers.
pub(crate) struct DirectoryTask {
    pub(super) state: DirectoryState,
    pub(super) turns: mpsc::Receiver<Turn>,
    pub(super) exited: CancellationToken,
}

impl DirectoryTask {
    /// Applies turns and worker completions until closed. Exiting for any reason,
    /// including a panic in a turn, cancels `exited` and signals every session and
    /// candidate the state still holds.
    pub(crate) async fn run(self) {
        // Declared first so it drops last: whoever observes `exited` also
        // observes the state's cleanup.
        let _exited = self.exited.clone().drop_guard();
        let DirectoryTask {
            mut state,
            mut turns,
            ..
        } = self;
        while !state.is_closed() {
            select! {
                biased;
                Some(completion) = state.completions.next(),
                    if !state.completions.is_empty() =>
                {
                    state.complete(completion);
                }
                turn = turns.recv() => match turn {
                    Some(turn) => turn(&mut state),
                    None => break,
                },
            }
        }
        // Turns still queued after close see a closed mailbox and report it.
        turns.close();
        while let Ok(turn) = turns.try_recv() {
            drop(turn);
        }
        state.close();
    }
}
