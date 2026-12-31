use super::client_and_room_of;
use crate::harness::{assert_call_slot_idle, wait_for_slot_room_call};

/// The largest room, counting the local user (`room::MAX_ROOM_MEMBERS`).
const MAX_ROOM_MEMBERS: usize = 256;

#[tokio::test(flavor = "multi_thread")]
async fn a_room_over_the_member_limit_is_refused() {
    let (client, members) = client_and_room_of(MAX_ROOM_MEMBERS + 1).await;

    let joined = client.telepathy.join_room(members).await;

    assert_eq!(
        joined.map_err(|error| error.to_string()),
        Err("A room can have at most 256 members".to_string())
    );
    assert_call_slot_idle(&client, "a refused room leaves the call slot free");
    client.telepathy.shutdown().await;
}

/// Without the member, this client would wait in a room that nobody else computes.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_with_a_member_id_that_cannot_be_read_is_refused() {
    let (client, members) = client_and_room_of(3).await;
    for unreadable in ["", "Björn", &members[1][1..]] {
        let mut members = members.clone();
        members[2] = unreadable.to_string();

        let joined = client.telepathy.join_room(members).await;

        assert!(joined.is_err(), "{unreadable:?} was left out: {joined:?}");
        assert_call_slot_idle(&client, "a refused room leaves the call slot free");
    }
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_at_the_member_limit_joins() {
    let (client, members) = client_and_room_of(MAX_ROOM_MEMBERS).await;

    client
        .telepathy
        .join_room(members)
        .await
        .expect("a full room joins");

    wait_for_slot_room_call(&client, "a full room").await;
    client.telepathy.end_call().await;
    assert_call_slot_idle(&client, "leaving the full room frees the call slot");
    client.telepathy.shutdown().await;
}
