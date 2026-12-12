use iroh::PublicKey;

/// Connection tie-breaker. The lower peer keeps its outbound connection.
/// Simultaneous Hello negotiation on a single stream is handled separately.
pub(crate) fn should_keep_new_session(
    local_peer: &PublicKey,
    peer: &PublicKey,
    new_is_client: bool,
) -> bool {
    new_is_client == (local_peer < peer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::SecretKey;

    #[test]
    fn session_collision_lower_peer_keeps_client_connection() {
        let first = SecretKey::generate().public();
        let second = SecretKey::generate().public();
        let (lower, higher) = if first < second {
            (first, second)
        } else {
            (second, first)
        };

        assert!(should_keep_new_session(&lower, &higher, true));
        assert!(!should_keep_new_session(&lower, &higher, false));
    }

    #[test]
    fn session_collision_higher_peer_keeps_server_connection() {
        let first = SecretKey::generate().public();
        let second = SecretKey::generate().public();
        let (lower, higher) = if first < second {
            (first, second)
        } else {
            (second, first)
        };

        assert!(!should_keep_new_session(&higher, &lower, true));
        assert!(should_keep_new_session(&higher, &lower, false));
    }
}
