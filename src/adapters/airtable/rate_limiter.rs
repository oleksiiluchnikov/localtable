use dashmap::DashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::sleep;

/// Token bucket rate limiter
pub struct RateLimiter {
    global_bucket: Arc<TokenBucket>,
    per_base_buckets: Arc<DashMap<String, TokenBucket>>,
    per_base_rate: u32,
}

impl RateLimiter {
    pub fn new(global_rate: u32, per_base_rate: u32) -> Self {
        Self {
            global_bucket: Arc::new(TokenBucket::new(global_rate, global_rate)),
            per_base_buckets: Arc::new(DashMap::new()),
            per_base_rate,
        }
    }

    /// Acquire permission to make request (waits if rate limited)
    pub async fn acquire(&self, base_id: &str) -> anyhow::Result<()> {
        // Check global rate limit
        while !self.global_bucket.try_acquire() {
            sleep(Duration::from_millis(20)).await;
        }

        // Ensure the per-base bucket exists, then immediately drop the DashMap
        // entry guard so we do NOT hold a shard lock across an await point.
        self.per_base_buckets
            .entry(base_id.to_string())
            .or_insert_with(|| TokenBucket::new(self.per_base_rate, self.per_base_rate));

        // Re-acquire a plain read reference (no exclusive lock held across await).
        loop {
            let acquired = self
                .per_base_buckets
                .get(base_id)
                .map(|b| b.try_acquire())
                .unwrap_or(true); // bucket vanished — treat as acquired
            if acquired {
                break;
            }
            sleep(Duration::from_millis(200)).await;
        }

        Ok(())
    }
}

struct TokenBucket {
    tokens: parking_lot::Mutex<f64>,
    capacity: u32,
    refill_rate: u32, // tokens per second
    last_refill: parking_lot::Mutex<Instant>,
}

impl TokenBucket {
    fn new(capacity: u32, refill_rate: u32) -> Self {
        Self {
            tokens: parking_lot::Mutex::new(capacity as f64),
            capacity,
            refill_rate,
            last_refill: parking_lot::Mutex::new(Instant::now()),
        }
    }

    fn try_acquire(&self) -> bool {
        self.refill();

        let mut tokens = self.tokens.lock();
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }

    fn refill(&self) {
        let mut last_refill = self.last_refill.lock();
        let now = Instant::now();
        let elapsed = now.duration_since(*last_refill).as_secs_f64();

        if elapsed > 0.0 {
            let mut tokens = self.tokens.lock();
            let new_tokens = elapsed * self.refill_rate as f64;
            *tokens = (*tokens + new_tokens).min(self.capacity as f64);
            *last_refill = now;
        }
    }
}
