use dashmap::DashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::sleep;

/// Official Airtable cooldown window after an HTTP 429 response.
const RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(30);

/// Token bucket rate limiter with per-base HTTP 429 cooldown tracking.
pub struct RateLimiter {
    global_bucket: Arc<TokenBucket>,
    per_base_buckets: Arc<DashMap<String, TokenBucket>>,
    per_base_cooldowns: Arc<DashMap<String, Instant>>,
    per_base_rate: u32,
}

impl RateLimiter {
    pub fn new(global_rate: u32, per_base_rate: u32) -> Self {
        Self {
            global_bucket: Arc::new(TokenBucket::new(global_rate, global_rate)),
            per_base_buckets: Arc::new(DashMap::new()),
            per_base_cooldowns: Arc::new(DashMap::new()),
            per_base_rate,
        }
    }

    /// Record an upstream HTTP 429 response for a base, activating the 30-second cooldown.
    pub fn record_rate_limit(&self, base_id: &str) {
        self.record_rate_limit_for(base_id, RATE_LIMIT_COOLDOWN);
    }

    /// Record an upstream HTTP 429 cooldown with an explicit duration.
    pub fn record_rate_limit_for(&self, base_id: &str, duration: Duration) {
        self.per_base_cooldowns
            .insert(base_id.to_string(), Instant::now() + duration);
    }

    /// Acquire permission to make a request, failing fast while a base cooldown is active.
    pub async fn acquire(&self, base_id: &str) -> anyhow::Result<()> {
        if let Some(until) = self.per_base_cooldowns.get(base_id).map(|entry| *entry) {
            let now = Instant::now();
            if now < until {
                let remaining = until.duration_since(now).as_secs().max(1);
                anyhow::bail!(
                    "Rate limited by Airtable (cooldown active for {}s for base {})",
                    remaining,
                    base_id
                );
            }
            self.per_base_cooldowns.remove(base_id);
        }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn per_base_cooldown_blocks_until_expired_without_affecting_other_bases() {
        let limiter = RateLimiter::new(50, 5);
        limiter.record_rate_limit_for("appLimited", Duration::from_millis(40));

        let err = limiter
            .acquire("appLimited")
            .await
            .expect_err("base in cooldown must fail fast");
        assert!(err.to_string().contains("cooldown active"));

        limiter
            .acquire("appOther")
            .await
            .expect("other bases must remain unaffected");

        sleep(Duration::from_millis(50)).await;
        limiter
            .acquire("appLimited")
            .await
            .expect("base should recover after cooldown expires");
    }
}
