use anyhow::{ensure, Result};
use serde::Serialize;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

pub type BenchFuture = Pin<Box<dyn Future<Output = Result<BenchObservation>> + Send>>;
type BenchRunner = Arc<dyn Fn() -> BenchFuture + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
pub struct BenchObservation {
    pub encoded_len: usize,
    pub operation_count: usize,
    pub record_count: usize,
    pub status: u16,
}

impl Default for BenchObservation {
    fn default() -> Self {
        Self {
            encoded_len: 0,
            operation_count: 1,
            record_count: 0,
            status: 0,
        }
    }
}

pub struct BenchScenario {
    pub id: String,
    pub label: String,
    run: BenchRunner,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchSummary {
    pub average_ms: f64,
    pub id: String,
    pub label: String,
    pub last_observation: BenchObservation,
    pub max_ms: f64,
    pub median_ms: f64,
    pub min_ms: f64,
    pub ops_per_second: f64,
    pub operations_per_run: usize,
    pub sample_count: usize,
}

impl BenchScenario {
    pub fn new<F, Fut>(id: impl Into<String>, label: impl Into<String>, run: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<BenchObservation>> + Send + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            run: Arc::new(move || Box::pin(run())),
        }
    }

    pub async fn execute(&self) -> Result<BenchObservation> {
        (self.run)().await
    }
}

pub async fn run_benchmarks(
    scenarios: &[BenchScenario],
    warmups: usize,
    measured_runs: usize,
) -> Result<Vec<BenchSummary>> {
    ensure!(measured_runs > 0, "measured_runs must be greater than zero");

    let mut summaries = Vec::with_capacity(scenarios.len());
    for scenario in scenarios {
        for _ in 0..warmups {
            scenario.execute().await?;
        }

        let mut elapsed_ms = Vec::with_capacity(measured_runs);
        let mut last_observation = BenchObservation::default();
        for _ in 0..measured_runs {
            let started_at = Instant::now();
            let observation = scenario.execute().await?;
            elapsed_ms.push(started_at.elapsed().as_secs_f64() * 1000.0);
            last_observation = observation;
        }

        let average_ms = average(&elapsed_ms);
        let operations_per_run = last_observation.operation_count.max(1);

        summaries.push(BenchSummary {
            average_ms,
            id: scenario.id.clone(),
            label: scenario.label.clone(),
            last_observation,
            max_ms: elapsed_ms.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            median_ms: median(&elapsed_ms),
            min_ms: elapsed_ms.iter().copied().fold(f64::INFINITY, f64::min),
            ops_per_second: (operations_per_run as f64 * 1000.0) / average_ms,
            operations_per_run,
            sample_count: elapsed_ms.len(),
        });
    }

    summaries.sort_by(|left, right| right.average_ms.total_cmp(&left.average_ms));
    Ok(summaries)
}

fn average(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let midpoint = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        (sorted[midpoint - 1] + sorted[midpoint]) / 2.0
    } else {
        sorted[midpoint]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn summaries_are_ranked_by_average_duration() {
        let slow = BenchScenario::new("slow", "Slow", || async {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            Ok(BenchObservation::default())
        });
        let fast = BenchScenario::new("fast", "Fast", || async {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            Ok(BenchObservation::default())
        });

        let summaries = run_benchmarks(&[fast, slow], 0, 2)
            .await
            .expect("benchmarks should run");

        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].id, "slow");
        assert_eq!(summaries[1].id, "fast");
    }

    #[test]
    fn median_handles_even_and_odd_sample_counts() {
        assert_eq!(median(&[1.0, 5.0, 3.0]), 3.0);
        assert_eq!(median(&[1.0, 4.0, 2.0, 3.0]), 2.5);
    }
}
