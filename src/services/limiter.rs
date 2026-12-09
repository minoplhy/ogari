// SPDX-License-Identifier: MIT
//! In-memory fixed-window failure counter (login, OIDC callbacks, delete tokens).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use crate::util::now;

pub struct RateLimiter {
    inner: Mutex<HashMap<String, (u32, i64)>>,
    max: u32,
    window: i64,
}

impl RateLimiter {
    /// Allow `max` failures per `window` seconds per key.
    pub fn new(max: u32, window: i64) -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
            max,
            window,
        }
    }

    /// Whether another attempt is allowed for every key.
    pub fn allowed(&self, keys: &[&str]) -> bool {
        let t = now();
        let map = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        keys.iter().all(|k| match map.get(*k) {
            Some((n, start)) if t - start < self.window => *n < self.max,
            _ => true,
        })
    }

    /// Record a failure for every key.
    pub fn fail(&self, keys: &[&str]) {
        let t = now();
        let mut map = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if map.len() > 100_000 {
            let window = self.window;
            map.retain(|_, (_, start)| t - *start < window);
        }
        for k in keys {
            let e = map.entry((*k).to_string()).or_insert((0, t));
            if t - e.1 >= self.window {
                *e = (0, t);
            }
            e.0 += 1;
        }
    }

    pub fn reset(&self, key: &str) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_max() {
        let l = RateLimiter::new(2, 60);
        assert!(l.allowed(&["a", "b"]));
        l.fail(&["a"]);
        l.fail(&["a"]);
        assert!(!l.allowed(&["a"]));
        assert!(!l.allowed(&["a", "b"]));
        assert!(l.allowed(&["b"]));
        l.reset("a");
        assert!(l.allowed(&["a"]));
    }
}
