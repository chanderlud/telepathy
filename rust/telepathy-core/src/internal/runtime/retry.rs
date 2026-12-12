const MANAGER_RETRY_BASE_MS: u64 = 500;
const MANAGER_RETRY_MAX_MS: u64 = 30_000;

/// Bounded exponential backoff before restarting the session manager.
/// Retry `n` waits `BASE * 2^(n-1)` milliseconds, capped at [`MANAGER_RETRY_MAX_MS`].
pub(crate) fn manager_retry_delay_ms(retries: u32) -> u64 {
    if retries == 0 {
        return 0;
    }
    let exponent = retries.saturating_sub(1).min(63);
    let multiplier = 1u64.checked_shl(exponent).unwrap_or(u64::MAX);
    MANAGER_RETRY_BASE_MS
        .saturating_mul(multiplier)
        .min(MANAGER_RETRY_MAX_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_retry_delay_schedule_is_bounded_exponential_backoff() {
        assert_eq!(manager_retry_delay_ms(0), 0);
        assert_eq!(manager_retry_delay_ms(1), MANAGER_RETRY_BASE_MS);
        assert_eq!(manager_retry_delay_ms(2), MANAGER_RETRY_BASE_MS * 2);
        assert_eq!(manager_retry_delay_ms(3), MANAGER_RETRY_BASE_MS * 4);
        assert_eq!(manager_retry_delay_ms(4), MANAGER_RETRY_BASE_MS * 8);
        assert_eq!(manager_retry_delay_ms(6), MANAGER_RETRY_BASE_MS * 32);
        assert_eq!(manager_retry_delay_ms(7), MANAGER_RETRY_MAX_MS);
        assert_eq!(manager_retry_delay_ms(8), MANAGER_RETRY_MAX_MS);
        assert_eq!(manager_retry_delay_ms(u32::MAX), MANAGER_RETRY_MAX_MS);
    }
}
