use super::*;
use tokio::time::advance;

const JUST_UNDER_THE_LIMIT: Duration = Duration::from_millis(7_999);
const ONCE_THE_PING_LEFT: Duration = Duration::from_millis(5_500);
const THE_REST_OF_THE_LIMIT: Duration = Duration::from_millis(2_500);

#[tokio::test(start_paused = true)]
async fn a_connection_nobody_challenges_may_stay_silent() {
    let mut silence = PeerSilence::new(40);
    advance(SILENCE_LIMIT * 4).await;
    assert_eq!(silence.observe(40, Some(7)), None);
}

#[tokio::test(start_paused = true)]
async fn a_challenge_is_unanswered_once_the_peer_was_silent_for_eight_seconds() {
    let mut silence = PeerSilence::new(40);
    silence.challenge(40, 10);
    advance(JUST_UNDER_THE_LIMIT).await;
    assert_eq!(silence.observe(40, Some(11)), None);

    advance(Duration::from_millis(1)).await;
    assert_eq!(silence.observe(40, Some(11)), Some(Challenge::Unanswered));
    assert_eq!(silence.observe(40, Some(12)), None, "a challenge ends once");
}

/// A device that sleeps, or a network that is down, silences both connections.
#[tokio::test(start_paused = true)]
async fn a_peer_that_is_silent_on_both_connections_is_not_given_up() {
    let mut silence = PeerSilence::new(40);
    silence.challenge(40, 10);
    for _ in 0..32 {
        advance(Duration::from_secs(1)).await;
        assert_eq!(silence.observe(40, Some(10)), None);
    }
}

/// Before the ping left, a peer that is heard elsewhere has not ignored it.
#[tokio::test(start_paused = true)]
async fn a_peer_heard_on_the_newer_connection_before_the_ping_left_is_not_given_up() {
    let mut silence = PeerSilence::new(40);
    silence.challenge(40, 10);
    advance(Duration::from_millis(5_499)).await;
    assert_eq!(silence.observe(40, Some(11)), None);

    advance(SILENCE_LIMIT * 4).await;
    assert_eq!(silence.observe(40, Some(11)), None);
}

#[tokio::test(start_paused = true)]
async fn a_peer_heard_on_the_newer_connection_once_the_ping_left_has_ignored_it() {
    let mut silence = PeerSilence::new(40);
    silence.challenge(40, 10);
    advance(ONCE_THE_PING_LEFT).await;
    assert_eq!(silence.observe(40, Some(11)), None);

    advance(THE_REST_OF_THE_LIMIT).await;
    assert_eq!(silence.observe(40, Some(11)), Some(Challenge::Unanswered));
}

/// The next run of a peer that was killed connects before the ping of the dead
/// connection leaves. Its own ping is answered later, and shows that the peer is there.
#[tokio::test(start_paused = true)]
async fn a_silent_connection_is_given_up_when_the_newer_one_is_heard_again() {
    let mut silence = PeerSilence::new(40);
    advance(Duration::from_secs(5)).await;
    silence.challenge(40, 10);
    advance(Duration::from_secs(4)).await;
    assert_eq!(silence.observe(40, Some(10)), None);

    advance(Duration::from_secs(1)).await;
    assert_eq!(silence.observe(40, Some(11)), Some(Challenge::Unanswered));
}

/// The peer was killed some time before its next run dials.
#[tokio::test(start_paused = true)]
async fn the_silence_before_the_challenge_counts() {
    let mut silence = PeerSilence::new(40);
    advance(ONCE_THE_PING_LEFT).await;
    assert_eq!(silence.observe(40, None), None);
    silence.challenge(40, 10);

    advance(THE_REST_OF_THE_LIMIT).await;
    assert_eq!(silence.observe(40, Some(10)), Some(Challenge::Unanswered));
}

/// What arrived just before the challenge shows when the peer was last there, and is
/// no answer to it.
#[tokio::test(start_paused = true)]
async fn a_datagram_from_before_the_challenge_restarts_the_silence_and_answers_nothing() {
    let mut silence = PeerSilence::new(40);
    advance(Duration::from_secs(5)).await;
    silence.challenge(41, 10);
    assert_eq!(silence.observe(41, Some(10)), None);

    advance(JUST_UNDER_THE_LIMIT).await;
    assert_eq!(silence.observe(41, Some(11)), None);
    advance(Duration::from_millis(1)).await;
    assert_eq!(silence.observe(41, Some(11)), Some(Challenge::Unanswered));
}

/// After two dials that crossed, the connection that lost waits behind the other for
/// good. A later gap in the network must not end the session then.
#[tokio::test(start_paused = true)]
async fn a_peer_heard_after_the_challenge_answers_it_for_good() {
    let mut silence = PeerSilence::new(40);
    silence.challenge(40, 10);
    advance(JUST_UNDER_THE_LIMIT).await;
    assert_eq!(silence.observe(41, Some(11)), Some(Challenge::Answered));

    advance(SILENCE_LIMIT * 4).await;
    assert_eq!(silence.observe(41, Some(12)), None);
}

#[tokio::test(start_paused = true)]
async fn every_newer_connection_challenges_again() {
    let mut silence = PeerSilence::new(40);
    silence.challenge(40, 10);
    assert_eq!(silence.observe(41, Some(10)), Some(Challenge::Answered));

    silence.challenge(41, 3);
    advance(ONCE_THE_PING_LEFT).await;
    assert_eq!(silence.observe(41, Some(4)), None);
    advance(THE_REST_OF_THE_LIMIT).await;
    assert_eq!(silence.observe(41, Some(4)), Some(Challenge::Unanswered));
}

/// The peer was away, and its answer on this connection may arrive after the one on
/// the newer connection.
#[tokio::test(start_paused = true)]
async fn a_peer_that_comes_back_on_the_newer_connection_first_can_still_answer() {
    let mut silence = PeerSilence::new(40);
    silence.challenge(40, 10);
    advance(SILENCE_LIMIT).await;
    assert_eq!(silence.observe(40, Some(11)), None);

    advance(JUST_UNDER_THE_LIMIT).await;
    assert_eq!(silence.observe(41, Some(12)), Some(Challenge::Answered));
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_comes_back_on_the_newer_connection_only_is_given_up_after_the_limit() {
    let mut silence = PeerSilence::new(40);
    silence.challenge(40, 10);
    advance(SILENCE_LIMIT).await;
    assert_eq!(silence.observe(40, Some(11)), None);

    advance(JUST_UNDER_THE_LIMIT).await;
    assert_eq!(silence.observe(40, Some(12)), None);
    advance(Duration::from_millis(1)).await;
    assert_eq!(silence.observe(40, Some(12)), Some(Challenge::Unanswered));
}

/// A count that can no longer be read says nothing about the peer.
#[tokio::test(start_paused = true)]
async fn a_newer_connection_that_is_gone_is_not_heard() {
    let mut silence = PeerSilence::new(40);
    silence.challenge(40, 10);
    advance(SILENCE_LIMIT).await;
    assert_eq!(silence.observe(40, None), None);
}
