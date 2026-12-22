use super::{
    BurstGuard, ContentMatcher, EvaluateResult, FirewallConfig, FirewallState, NappletPolicy,
    Observation, RateLimit, config, create_state, default_config, deserialize, evaluate, serialize,
};
use crate::RateLimitError;
use std::io;

/// Optional host storage for legacy policy settings. Counters stay ephemeral.
pub trait FirewallPersistence: Send {
    /// Save a configuration. An empty string clears the stored value.
    fn persist(&mut self, serialized: &str) -> io::Result<()>;

    /// Read the stored configuration if one exists.
    fn load(&mut self) -> io::Result<Option<String>>;
}

/// Legacy rules and per-instance counters with explicit persistence.
pub struct FirewallStateContainer {
    config: FirewallConfig,
    counters: FirewallState,
    persistence: Option<Box<dyn FirewallPersistence>>,
    on_mutation: Option<Box<dyn FnMut() + Send>>,
}

/// Create a legacy adapter. Pass `None` to keep settings in memory only.
///
/// Call [`FirewallStateContainer::load`] to read persisted settings.
pub fn create_firewall_state(
    persistence: Option<Box<dyn FirewallPersistence>>,
) -> FirewallStateContainer {
    FirewallStateContainer {
        config: default_config(),
        counters: create_state(),
        persistence,
        on_mutation: None,
    }
}

impl FirewallStateContainer {
    /// Register the runtime observer invoked before each validated settings change.
    pub fn with_mutation_observer(mut self, callback: impl FnMut() + Send + 'static) -> Self {
        self.on_mutation = Some(Box::new(callback));
        self
    }

    fn mutate(&mut self, next: FirewallConfig) {
        if let Some(callback) = &mut self.on_mutation {
            callback();
        }
        self.config = next;
    }

    /// Check an operation, advance the counters and return the decision and snapshot.
    ///
    /// # Errors
    ///
    /// Invalid input returns [`RateLimitError`] and leaves the counters unchanged.
    pub fn evaluate(
        &mut self,
        observation: &Observation,
    ) -> Result<EvaluateResult, RateLimitError> {
        let result = evaluate(&self.config, &self.counters, observation)?;
        self.counters = result.new_state.clone();
        Ok(result)
    }

    /// Forget one lifecycle's startup count while preserving operation tokens.
    pub fn reset_init_budget(&mut self, init_key: &str) {
        self.counters.bursts.remove(init_key);
    }

    /// Set a policy override without resetting the application's counters.
    pub fn set_policy(&mut self, napplet: &str, policy: NappletPolicy) {
        self.mutate(config::set_policy(&self.config, napplet, policy));
    }

    /// Set the token budget for one operation class.
    pub fn set_rate_limit(&mut self, napplet: &str, op_class: &str, limit: RateLimit) {
        self.mutate(config::set_rate_limit(
            &self.config,
            napplet,
            op_class,
            limit,
        ));
    }

    /// Set a fallback rate for one application's unlisted operations.
    pub fn set_global_rate(&mut self, napplet: &str, limit: RateLimit) {
        self.mutate(config::set_global_rate(&self.config, napplet, limit));
    }

    /// Change the background multiplier for subsequent operations.
    ///
    /// # Errors
    ///
    /// The multiplier must be finite and positive.
    pub fn set_unfocused_multiplier(&mut self, multiplier: f64) -> Result<(), RateLimitError> {
        self.mutate(config::set_unfocused_multiplier(&self.config, multiplier)?);
        Ok(())
    }

    /// Replace the startup budget without resetting existing counts.
    ///
    /// # Errors
    ///
    /// The window must be finite and nonnegative. The count must be a safe integer.
    pub fn set_burst_guard(&mut self, guard: BurstGuard) -> Result<(), RateLimitError> {
        self.mutate(config::set_burst_guard(&self.config, guard)?);
        Ok(())
    }

    /// Append a content rule. Earlier matching rules take precedence.
    pub fn add_matcher(&mut self, matcher: ContentMatcher) {
        self.mutate(config::add_matcher(&self.config, matcher));
    }

    /// Inspect the installed policy.
    pub fn get_config(&self) -> &FirewallConfig {
        &self.config
    }

    /// Save settings when a storage adapter is installed. Write failures are best effort.
    pub fn persist(&mut self) {
        if let Some(storage) = &mut self.persistence {
            let _ = storage.persist(&serialize(&self.config));
        }
    }

    /// Read stored settings without changing live counters. Read failures restore defaults.
    /// Missing and empty values leave the installed settings unchanged.
    pub fn load(&mut self) {
        let Some(storage) = &mut self.persistence else {
            return;
        };
        match storage.load() {
            Ok(Some(raw)) if !raw.is_empty() => self.config = deserialize(&raw),
            Err(_) => self.config = default_config(),
            _ => {}
        }
    }

    /// Reset settings and counters and clear persisted settings on a best-effort basis.
    pub fn clear(&mut self) {
        self.config = default_config();
        self.counters = create_state();
        if let Some(storage) = &mut self.persistence {
            let _ = storage.persist("");
        }
    }
}
