//! What an experiment has spent, shared by all its models.

use std::collections::BTreeMap;

use gadk_genai::GenerateContentResponseUsageMetadata;
use gadk_guard::{ModelPrice, TokenUsage};
use parking_lot::Mutex;

/// Adds up the cost of model calls and says when the cap is reached.
pub struct CostMeter {
    max_usd: f64,
    prices: BTreeMap<String, ModelPrice>,
    spent: Mutex<f64>,
}

impl CostMeter {
    /// `prices` by `models.yaml` name.
    pub fn new(max_usd: f64, prices: BTreeMap<String, ModelPrice>) -> Self {
        Self {
            max_usd,
            prices,
            spent: Mutex::new(0.0),
        }
    }

    pub fn total_usd(&self) -> f64 {
        *self.spent.lock()
    }

    pub fn reached(&self) -> bool {
        self.total_usd() >= self.max_usd
    }

    /// Records one reply of `model`. Fails when the model has no price.
    pub fn record(
        &self,
        model: &str,
        usage: &GenerateContentResponseUsageMetadata,
    ) -> Result<(), String> {
        let price = self
            .prices
            .get(model)
            .ok_or_else(|| format!("model {model:?} has no price"))?;
        *self.spent.lock() += token_usage(usage).cost(price);
        Ok(())
    }
}

fn token_usage(u: &GenerateContentResponseUsageMetadata) -> TokenUsage {
    let n = |v: i32| u64::try_from(v).unwrap_or(0);
    TokenUsage::new(
        n(u.prompt_token_count) + n(u.tool_use_prompt_token_count),
        n(u.cached_content_token_count),
        n(u.candidates_token_count),
        n(u.thoughts_token_count),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn cost_adds_up_to_the_cap() {
        let prices = BTreeMap::from([("m".to_owned(), ModelPrice::new(1.0, 2.0))]);
        let meter = CostMeter::new(0.000_04, prices);
        let usage = GenerateContentResponseUsageMetadata {
            prompt_token_count: 10,
            candidates_token_count: 5,
            ..Default::default()
        };
        meter.record("m", &usage).unwrap();
        assert!((meter.total_usd() - 0.000_02).abs() < 1e-12);
        assert!(!meter.reached());
        meter.record("m", &usage).unwrap();
        assert!(meter.reached());
        assert!(meter.record("other", &usage).is_err());
    }
}
