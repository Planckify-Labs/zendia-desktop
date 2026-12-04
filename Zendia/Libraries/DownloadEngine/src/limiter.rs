// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Live-adjustable async token-bucket rate limiter used for per-download and shared global bandwidth caps.
//!
//! Dynamic limit changes wake parked sleepers immediately via [`tokio::sync::Notify`] so raising or clearing a cap
//! takes effect in `< 50 ms` (well within the `< 200 ms` responsiveness budget), and [`RateLimiter::acquire`] returns
//! the exact duration spent sleeping so worker network-speed monitoring can exclude limiter wait time.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

const MAX_SLEEP_SLICE: Duration = Duration::from_millis(50);

struct BucketState {
    last_refill: Instant,
    available_bytes: f64,
}

/// Thread-safe bandwidth limiter (`0` = unlimited).
pub struct RateLimiter {
    limit_bps: AtomicU64,
    bucket: Mutex<BucketState>,
    changed: Notify,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(None)
    }
}

impl RateLimiter {
    pub fn new(limit_bytes_per_sec: Option<u64>) -> Self {
        let rate = limit_bytes_per_sec.unwrap_or(0);
        Self {
            limit_bps: AtomicU64::new(rate),
            bucket: Mutex::new(BucketState {
                last_refill: Instant::now(),
                available_bytes: (rate as f64 * 0.25).max(16_384.0),
            }),
            changed: Notify::new(),
        }
    }

    /// Updates the bandwidth limit at runtime (`None` or `Some(0)` removes the cap) and wakes parked tasks immediately.
    pub fn set_limit(&self, limit_bytes_per_sec: Option<u64>) {
        let rate = limit_bytes_per_sec.unwrap_or(0);
        self.limit_bps.store(rate, Ordering::SeqCst);
        {
            let mut guard = self.bucket.lock().unwrap_or_else(|e| e.into_inner());
            guard.last_refill = Instant::now();
            guard.available_bytes = if rate == 0 {
                0.0
            } else {
                (rate as f64 * 0.2).clamp(4096.0, 65_536.0)
            };
        }
        self.changed.notify_waiters();
    }

    pub fn limit(&self) -> Option<u64> {
        let v = self.limit_bps.load(Ordering::SeqCst);
        (v > 0).then_some(v)
    }

    /// Acquires `bytes` tokens from the bucket, sleeping if needed and returning the total wall time spent waiting.
    pub async fn acquire(&self, bytes: usize) -> Duration {
        if bytes == 0 || self.limit_bps.load(Ordering::Relaxed) == 0 {
            return Duration::ZERO;
        }

        let wait_started = Instant::now();
        let mut remaining_needed = bytes as f64;

        loop {
            let rate = self.limit_bps.load(Ordering::SeqCst);
            if rate == 0 {
                return wait_started.elapsed();
            }

            let sleep_dur = {
                let mut guard = self.bucket.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                let elapsed = now.duration_since(guard.last_refill).as_secs_f64();
                guard.last_refill = now;
                let burst_cap = (rate as f64 * 0.25).clamp(8192.0, 262_144.0);
                guard.available_bytes = (guard.available_bytes + elapsed * rate as f64).min(burst_cap);

                if guard.available_bytes >= remaining_needed {
                    guard.available_bytes -= remaining_needed;
                    return wait_started.elapsed();
                }

                if guard.available_bytes > 0.0 {
                    remaining_needed -= guard.available_bytes;
                    guard.available_bytes = 0.0;
                }

                let needed_secs = (remaining_needed / rate as f64).max(0.001);
                Duration::from_secs_f64(needed_secs).min(MAX_SLEEP_SLICE)
            };

            tokio::select! {
                _ = tokio::time::sleep(sleep_dur) => {}
                _ = self.changed.notified() => {}
            }
        }
    }
}

/// Acquires `bytes` across both an optional per-download bucket and an optional global bucket, returning total wait time.
pub async fn acquire_hierarchical(
    download_limiter: Option<&RateLimiter>,
    global_limiter: Option<&RateLimiter>,
    bytes: usize,
) -> Duration {
    let mut waited = Duration::ZERO;
    if let Some(dl) = download_limiter {
        waited += dl.acquire(bytes).await;
    }
    if let Some(gl) = global_limiter {
        waited += gl.acquire(bytes).await;
    }
    waited
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn raising_limit_wakes_parked_worker_under_100ms() {
        let limiter = Arc::new(RateLimiter::new(Some(1024))); // 1 KiB/s
        // Drain initial burst and request 64 KiB (would take ~60s at 1 KiB/s).
        let limiter_bg = Arc::clone(&limiter);
        let started = Instant::now();
        let handle = tokio::spawn(async move { limiter_bg.acquire(64 * 1024).await });

        tokio::time::sleep(Duration::from_millis(30)).await;
        let cleared_at = Instant::now();
        limiter.set_limit(None);

        let waited = handle.await.unwrap();
        assert!(
            cleared_at.elapsed() < Duration::from_millis(100),
            "expected immediate wake-up on set_limit(None), took {:?}",
            cleared_at.elapsed()
        );
        assert!(waited >= Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_millis(200));
    }

    #[tokio::test]
    async fn hierarchical_limiter_enforces_rate_cap() {
        let dl = RateLimiter::new(Some(100 * 1024)); // 100 KiB/s
        let gl = RateLimiter::new(Some(200 * 1024));
        let started = Instant::now();
        let mut total_waited = Duration::ZERO;
        for _ in 0..4 {
            total_waited += acquire_hierarchical(Some(&dl), Some(&gl), 16 * 1024).await;
        }
        // 64 KiB minus <= 25 KiB initial burst => ~39 KiB at 100 KiB/s => ~350 ms.
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert!(total_waited >= Duration::from_millis(250));
    }
}
