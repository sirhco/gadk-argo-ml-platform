//! What an experiment has spent, shared by all its models.

use std::collections::BTreeMap;
use std::sync::Arc;

use gadk_genai::GenerateContentResponseUsageMetadata;
use gadk_guard::{ModelPrice, TokenUsage};
use parking_lot::Mutex;
use tokio_util::sync::CancellationToken;

/// The error a model call gets once the experiment's cost cap is reached.
pub const COST_CAP_REACHED: &str = "cost cap reached: max_cost_usd";

/// The error a model call gets once the experiment was told to stop.
pub const INTERRUPTED: &str = "interrupted";

/// Adds up the cost of model calls and starts none once the cap is reached or the experiment is
/// interrupted.
pub struct CostMeter {
    max_usd: f64,
    prices: BTreeMap<String, ModelPrice>,
    /// Cancelled when the experiment is interrupted.
    stop: CancellationToken,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    spent: f64,
    estimated_calls: u64,
    next_id: u64,
    /// The worst case of each call whose cost is not known yet.
    open: BTreeMap<u64, f64>,
    /// Whether the interruption has kept a call from starting.
    cut_short: bool,
}

impl State {
    fn estimate(&mut self, id: u64) {
        if let Some(worst_case) = self.open.remove(&id) {
            self.spent += worst_case;
            self.estimated_calls += 1;
        }
    }
}

impl CostMeter {
    /// `prices` by `models.yaml` name. Once `stop` is cancelled no call starts, and calls in progress
    /// go on.
    pub fn new(
        max_usd: f64,
        prices: BTreeMap<String, ModelPrice>,
        stop: CancellationToken,
    ) -> Self {
        Self {
            max_usd,
            prices,
            stop,
            state: Mutex::default(),
        }
    }

    pub fn total_usd(&self) -> f64 {
        self.state.lock().spent
    }

    pub fn reached(&self) -> bool {
        self.total_usd() >= self.max_usd
    }

    /// How many calls were charged their worst case.
    pub fn estimated_calls(&self) -> u64 {
        self.state.lock().estimated_calls
    }

    /// Whether the interruption has kept a call from starting.
    pub fn cut_short(&self) -> bool {
        self.state.lock().cut_short
    }

    /// Starts a call of `model`, which costs at most `worst_case`. Fails when the cap is reached,
    /// after the interruption, or when the model has no price.
    pub fn start(self: &Arc<Self>, model: &str, worst_case: &TokenUsage) -> Result<Call, String> {
        let price = self
            .prices
            .get(model)
            .cloned()
            .ok_or_else(|| format!("model {model:?} has no price"))?;
        let mut state = self.state.lock();
        if self.stop.is_cancelled() {
            state.cut_short = true;
            return Err(INTERRUPTED.to_owned());
        }
        if state.spent >= self.max_usd {
            return Err(COST_CAP_REACHED.to_owned());
        }
        let id = state.next_id;
        state.next_id += 1;
        state.open.insert(id, worst_case.cost(&price));
        Ok(Call {
            meter: self.clone(),
            id,
            price,
        })
    }

    /// Charges the worst case of every call still open. For the end of an experiment, when a
    /// cancelled call may not have been dropped yet.
    pub fn close(&self) {
        let mut state = self.state.lock();
        while let Some((&id, _)) = state.open.first_key_value() {
            state.estimate(id);
        }
    }
}

/// A call in progress. It is charged once: what it used, nothing, or, when it is dropped before
/// either is known, its worst case.
pub struct Call {
    meter: Arc<CostMeter>,
    id: u64,
    price: ModelPrice,
}

impl Call {
    /// Charges what the reply used. False when `usage` holds no counts; the call stays open.
    pub fn charge(&self, usage: Option<&GenerateContentResponseUsageMetadata>) -> bool {
        let usage = usage.map(token_usage).unwrap_or_default();
        if usage.input + usage.output + usage.reasoning == 0 {
            return false;
        }
        let mut state = self.meter.state.lock();
        if state.open.remove(&self.id).is_some() {
            state.spent += usage.cost(&self.price);
        }
        true
    }

    /// Charges nothing, because the provider did no work.
    pub fn free(&self) {
        self.meter.state.lock().open.remove(&self.id);
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.meter.state.lock().estimate(self.id);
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

    fn meter() -> Arc<CostMeter> {
        let prices = BTreeMap::from([("m".to_owned(), ModelPrice::new(1.0, 2.0))]);
        Arc::new(CostMeter::new(0.000_04, prices, CancellationToken::new()))
    }

    fn spent(m: &CostMeter, millionths: f64) -> bool {
        (m.total_usd() - millionths / 1e6).abs() < 1e-12
    }

    fn start(m: &Arc<CostMeter>, model: &str) -> Result<Call, String> {
        m.start(model, &TokenUsage::new(20, 0, 10, 0))
    }

    #[test]
    fn cost_adds_up_to_the_cap() {
        let meter = meter();
        let usage = GenerateContentResponseUsageMetadata {
            prompt_token_count: 10,
            candidates_token_count: 5,
            ..Default::default()
        };
        for total in [20.0, 40.0] {
            assert!(!meter.reached());
            let call = start(&meter, "m").unwrap();
            assert!(call.charge(Some(&usage)));
            // Once is enough.
            assert!(call.charge(Some(&usage)));
            drop(call);
            assert!(spent(&meter, total));
        }
        assert!(meter.reached());
        assert_eq!(meter.estimated_calls(), 0);
        let refused = |model| start(&meter, model).err().unwrap();
        assert_eq!(refused("m"), COST_CAP_REACHED);
        assert_eq!(refused("other"), "model \"other\" has no price");
    }

    #[test]
    fn an_unknown_cost_is_the_worst_case() {
        let meter = meter();
        start(&meter, "m").unwrap().free();
        assert!(spent(&meter, 0.0));
        let call = start(&meter, "m").unwrap();
        assert!(!call.charge(None));
        assert!(!call.charge(Some(&Default::default())));
        drop(call);
        assert!(spent(&meter, 40.0));
        assert_eq!(meter.estimated_calls(), 1);
    }

    #[test]
    fn an_interruption_stops_new_calls_only() {
        let meter = meter();
        let call = start(&meter, "m").unwrap();
        meter.stop.cancel();
        assert!(!meter.cut_short());
        let usage = GenerateContentResponseUsageMetadata {
            prompt_token_count: 10,
            ..Default::default()
        };
        assert!(call.charge(Some(&usage)));
        assert!(spent(&meter, 10.0));
        assert_eq!(start(&meter, "m").err().unwrap(), INTERRUPTED);
        assert!(meter.cut_short());
    }

    #[test]
    fn closing_charges_open_calls_once() {
        let meter = meter();
        let call = start(&meter, "m").unwrap();
        assert!(spent(&meter, 0.0));
        meter.close();
        drop(call);
        assert!(spent(&meter, 40.0));
        assert_eq!(meter.estimated_calls(), 1);
    }
}
