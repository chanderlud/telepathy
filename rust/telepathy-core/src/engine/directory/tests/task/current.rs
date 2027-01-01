//! The directory that is live across manager iterations.

use super::{publish, spawn_directory};
use crate::engine::call::slot::CallSlot;
use crate::engine::directory::{CurrentDirectory, DirectoryHandle, RoomSessions};
use iroh::SecretKey;
use std::sync::Arc;
use uuid::Uuid;

/// The manager restarts with the same identity, and later with another one.
#[tokio::test]
async fn a_restart_keeps_the_hang_ups_of_its_identity_only() {
    const OFFER: u64 = 0x5f3a_9c1e_d2b4_8e07;
    let key = || SecretKey::generate().public();
    let (ines, work_profile, peer) = (key(), key(), key());
    let directories = CurrentDirectory::default();
    let restart_as = |identity| {
        let (directory, _task) = DirectoryHandle::new(CallSlot::default(), Default::default());
        directories.install(&directory, identity);
        directory
    };
    restart_as(ines);
    directories.record_withdrawn_offer(peer, OFFER);

    let restarted = restart_as(ines);
    let session = uuid::Uuid::new_v4();
    assert_eq!(restarted.withdrawn().take_unsent(peer, session), [OFFER]);

    let switched = restart_as(work_profile);
    let session = uuid::Uuid::new_v4();
    assert!(switched.withdrawn().take_unsent(peer, session).is_empty());
}

/// A room can outlive a manager iteration, so it asks whichever directory is live.
#[tokio::test]
async fn only_the_live_directory_answers_for_rooms_and_public_operations() {
    let slot = CallSlot::default();
    let identity = SecretKey::generate().public();
    let peer = SecretKey::generate().public();
    let directories = Arc::new(CurrentDirectory::default());
    let rooms = RoomSessions::new(Arc::clone(&directories));
    assert!(!rooms.is_current(peer, Uuid::new_v4()).await);

    let ended = spawn_directory(&slot);
    let old_session = publish(&ended, peer).await;
    directories.install(&ended, identity);
    assert!(rooms.is_current(peer, old_session.id).await);
    let live = spawn_directory(&slot);
    let session = publish(&live, peer).await;
    directories.install(&live, identity);

    directories.withdraw(&ended);

    assert_eq!(directories.session(&peer).await.unwrap().id, session.id);
    assert!(rooms.is_current(peer, session.id).await);
    assert!(!rooms.is_current(peer, old_session.id).await);
    rooms.notify_members(&[peer], 3).await;
    assert_eq!(session.take_room_reconcile_generation(), Some(3));
    assert_eq!(old_session.take_room_reconcile_generation(), None);

    directories.withdraw(&live);
    assert!(directories.get().is_none());
    assert!(!rooms.is_current(peer, session.id).await);
}
