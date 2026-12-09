// SPDX-License-Identifier: MIT
//! Quota enforcement with in-flight reservations, so parallel uploads by the same
//! user cannot together overshoot the limit.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use crate::domain::quota::fits;

#[derive(Default)]
pub struct QuotaTracker {
    reserved: Mutex<HashMap<i64, u64>>,
}

/// Bytes held for an upload in progress; released on drop.
pub struct Reservation {
    tracker: Arc<QuotaTracker>,
    user_id: i64,
    bytes: u64,
    limit: u64,
    used: u64,
}

impl QuotaTracker {
    /// Reserve `bytes` for `user_id` if `used + reserved + bytes` fits under `limit`.
    pub fn try_reserve(
        self: &Arc<Self>,
        user_id: i64,
        limit: u64,
        used: u64,
        bytes: u64,
    ) -> Option<Reservation> {
        let mut map = self.reserved.lock().unwrap_or_else(PoisonError::into_inner);
        let held = map.get(&user_id).copied().unwrap_or(0);
        if !fits(limit, used, held, bytes) {
            return None;
        }
        *map.entry(user_id).or_insert(0) += bytes;
        Some(Reservation {
            tracker: Arc::clone(self),
            user_id,
            bytes,
            limit,
            used,
        })
    }

    fn release(&self, user_id: i64, bytes: u64) {
        let mut map = self.reserved.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(v) = map.get_mut(&user_id) {
            *v = v.saturating_sub(bytes);
            if *v == 0 {
                map.remove(&user_id);
            }
        }
    }

    /// Currently reserved bytes for a user.
    pub fn reserved(&self, user_id: i64) -> u64 {
        self.reserved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&user_id)
            .copied()
            .unwrap_or(0)
    }
}

impl Reservation {
    /// Make sure at least `total` bytes are reserved; false if that breaks the quota.
    pub fn ensure(&mut self, total: u64) -> bool {
        if total <= self.bytes {
            return true;
        }
        let extra = total - self.bytes;
        let mut map = self
            .tracker
            .reserved
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let held = map.get(&self.user_id).copied().unwrap_or(0);
        if !fits(self.limit, self.used, held, extra) {
            return false;
        }
        *map.entry(self.user_id).or_insert(0) += extra;
        self.bytes = total;
        true
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.tracker.release(self.user_id, self.bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_reservations_cannot_overshoot() {
        let t = Arc::new(QuotaTracker::default());
        let a = t.try_reserve(1, 100, 20, 50).unwrap();
        assert!(
            t.try_reserve(1, 100, 20, 40).is_none(),
            "20 used + 50 held + 40 > 100"
        );
        let mut b = t.try_reserve(1, 100, 20, 30).unwrap();
        assert!(!b.ensure(31));
        drop(a);
        assert!(b.ensure(80));
        assert_eq!(t.reserved(1), 80);
        drop(b);
        assert_eq!(t.reserved(1), 0);
        assert!(t.try_reserve(2, 0, u64::MAX, 1).is_some(), "0 = unlimited");
    }
}
