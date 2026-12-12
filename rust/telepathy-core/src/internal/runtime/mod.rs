mod core;
mod endpoint;
mod intent;
mod manager_states;
mod peer_crypto;
pub(crate) mod retry;
pub(crate) mod room_dials;

pub use core::{CoreState, TelepathyCore};
pub(crate) use core::{RoomControllerCleanup, RoomControllerOutcome, RoomControllerStart};
pub use intent::PreparedIdentitySwitch;
pub(crate) use intent::{RuntimeIntent, RuntimeSnapshot};

#[cfg(feature = "flutter")]
pub(crate) use flutter_rust_bridge::JoinHandle;
use std::future::Future;
#[cfg(all(feature = "native", not(feature = "flutter")))]
pub(crate) use tokio::task::JoinHandle;

pub(crate) fn spawn_task<F, T>(future: F) -> JoinHandle<T>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    #[cfg(feature = "flutter")]
    {
        flutter_rust_bridge::spawn(future)
    }

    #[cfg(all(feature = "native", not(feature = "flutter")))]
    {
        tokio::spawn(future)
    }
}
