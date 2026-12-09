// SPDX-License-Identifier: MIT
//! Quota arithmetic. A limit of 0 means unlimited.

/// The limit that applies to a user: their own value, else the instance default.
pub fn effective_limit(user_quota: Option<i64>, default: u64) -> u64 {
    match user_quota {
        Some(q) if q >= 0 => q as u64,
        _ => default,
    }
}

/// Whether `incoming` more bytes fit, given what is stored and what is in flight.
pub fn fits(limit: u64, used: u64, reserved: u64, incoming: u64) -> bool {
    limit == 0 || used.saturating_add(reserved).saturating_add(incoming) <= limit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits() {
        assert_eq!(effective_limit(None, 100), 100);
        assert_eq!(effective_limit(Some(0), 100), 0);
        assert_eq!(effective_limit(Some(50), 100), 50);
        assert!(fits(0, u64::MAX, u64::MAX, 1));
        assert!(fits(100, 50, 20, 30));
        assert!(!fits(100, 50, 20, 31));
    }
}
