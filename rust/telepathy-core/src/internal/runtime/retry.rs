const MANAGER_RETRY_BASE_MS: u64 = 500;
const MANAGER_RETRY_MAX_MS: u64 = 30_000;

/// The wait before attempt `n` + 1: `base * 2^(n-1)`, capped at `max`.
pub(crate) fn exponential_backoff_ms(base: u64, max: u64, attempts: u32) -> u64 {
    if attempts == 0 {
        return 0;
    }
    let multiplier = 1u64
        .checked_shl(attempts - 1)
        .filter(|multiplier| *multiplier != 0)
        .unwrap_or(u64::MAX);
    base.saturating_mul(multiplier).min(max)
}

/// The wait before restarting the session manager for retry `n`.
pub(crate) fn manager_retry_delay_ms(retries: u32) -> u64 {
    exponential_backoff_ms(MANAGER_RETRY_BASE_MS, MANAGER_RETRY_MAX_MS, retries)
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
