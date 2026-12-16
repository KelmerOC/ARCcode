//! Capability, context window, and `effective_tpm_cap` guards plus EMA metering.

use serde::{Deserialize, Serialize};

/// Model capabilities and effective throughput limits (`effective_tpm_cap`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCapabilities {
    /// Nominal maximum context window in tokens.
    pub max_context_tokens: usize,
    /// Real tokens-per-minute ceiling (e.g. Groq Free = `8_000` despite 128K window).
    pub effective_tpm_cap: Option<usize>,
    /// Whether the model supports structured function/tool calling.
    pub supports_tools: bool,
    /// Whether strict JSON Schema output is supported.
    pub supports_json_schema: bool,
    /// Whether image/vision inputs are supported.
    pub supports_vision: bool,
}

/// Model metadata entry compatible with embedded `models.dev`-style catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCatalogEntry {
    pub provider_id: String,
    pub model_id: String,
    pub display_name: String,
    pub tier: u8,
    pub is_free: bool,
    pub capabilities: ModelCapabilities,
    pub input_cost_per_m: f64,
    pub output_cost_per_m: f64,
}

/// Minimum capabilities and token budget required by the current turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRequirements {
    pub estimated_prompt_tokens: usize,
    pub needs_tools: bool,
    pub needs_json_schema: bool,
    pub needs_vision: bool,
}

/// Reason a candidate model failed the capability/context/TPM guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardRejection {
    ExceedsContextWindow {
        estimated: usize,
        max_context: usize,
    },
    ExceedsEffectiveTpmCap {
        estimated: usize,
        effective_tpm_cap: usize,
    },
    MissingToolSupport,
    MissingJsonSchemaSupport,
    MissingVisionSupport,
}

/// Enforces `estimated_prompt_tokens <= min(max_context_tokens, effective_tpm_cap)`
/// and strictly forbids silent tool-calling downgrades.
pub fn evaluate_candidate(
    caps: &ModelCapabilities,
    req: &TurnRequirements,
) -> Result<(), GuardRejection> {
    if req.needs_tools && !caps.supports_tools {
        return Err(GuardRejection::MissingToolSupport);
    }
    if req.needs_json_schema && !caps.supports_json_schema {
        return Err(GuardRejection::MissingJsonSchemaSupport);
    }
    if req.needs_vision && !caps.supports_vision {
        return Err(GuardRejection::MissingVisionSupport);
    }
    if req.estimated_prompt_tokens > caps.max_context_tokens {
        return Err(GuardRejection::ExceedsContextWindow {
            estimated: req.estimated_prompt_tokens,
            max_context: caps.max_context_tokens,
        });
    }
    if let Some(tpm_cap) = caps.effective_tpm_cap
        && req.estimated_prompt_tokens > tpm_cap
    {
        return Err(GuardRejection::ExceedsEffectiveTpmCap {
            estimated: req.estimated_prompt_tokens,
            effective_tpm_cap: tpm_cap,
        });
    }
    Ok(())
}

/// Provenance of displayed context/token metrics (`Exacto` vs `Estimado` vs `CLI`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextUsageSource {
    Exact,
    Estimated,
    CliManaged,
}

/// Threshold alert level for the UI context bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextAlert {
    Normal,
    Warning75,
    Critical90,
}

/// Context bar telemetry passed from runtime to UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextMeter {
    pub used_tokens: usize,
    pub max_tokens: usize,
    pub source: ContextUsageSource,
    /// `true` while awaiting delayed generation accounting (e.g. OpenRouter 500-1500 ms).
    pub provisional: bool,
}

impl ContextMeter {
    /// Normalized fill ratio in `[0.0, 1.0+]`.
    pub fn ratio(&self) -> f64 {
        if self.max_tokens == 0 {
            return 0.0;
        }
        self.used_tokens as f64 / self.max_tokens as f64
    }

    /// Alert tier (`Warning75` at >=75%, `Critical90` at >=90%).
    pub fn alert(&self) -> ContextAlert {
        let pct = self.ratio();
        if pct >= 0.90 {
            ContextAlert::Critical90
        } else if pct >= 0.75 {
            ContextAlert::Warning75
        } else {
            ContextAlert::Normal
        }
    }
}

/// Exponential moving average calibrator aligning local BPE estimates to provider `usage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmaTokenCalibrator {
    pub factor: f64,
    pub alpha: f64,
    pub samples: u64,
}

impl Default for EmaTokenCalibrator {
    fn default() -> Self {
        Self {
            factor: 1.0,
            alpha: 0.25,
            samples: 0,
        }
    }
}

impl EmaTokenCalibrator {
    /// Updates the calibration multiplier using an observed `(estimated, actual)` pair.
    pub fn observe(&mut self, estimated: usize, actual: usize) {
        if estimated == 0 || actual == 0 {
            return;
        }
        let observed_ratio = (actual as f64 / estimated as f64).clamp(0.25, 4.0);
        if self.samples == 0 {
            self.factor = observed_ratio;
        } else {
            self.factor = self.alpha * observed_ratio + (1.0 - self.alpha) * self.factor;
        }
        self.samples += 1;
    }

    /// Applies the current EMA correction factor to a raw BPE estimate.
    pub fn calibrate(&self, estimated: usize) -> usize {
        ((estimated as f64) * self.factor).round() as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_blocks_effective_tpm_cap_and_missing_tools() {
        let groq_like = ModelCapabilities {
            max_context_tokens: 128_000,
            effective_tpm_cap: Some(8_000),
            supports_tools: true,
            supports_json_schema: true,
            supports_vision: false,
        };
        let req = TurnRequirements {
            estimated_prompt_tokens: 10_000,
            needs_tools: true,
            needs_json_schema: false,
            needs_vision: false,
        };
        assert_eq!(
            evaluate_candidate(&groq_like, &req),
            Err(GuardRejection::ExceedsEffectiveTpmCap {
                estimated: 10_000,
                effective_tpm_cap: 8_000
            })
        );

        let no_tools = ModelCapabilities {
            max_context_tokens: 128_000,
            effective_tpm_cap: None,
            supports_tools: false,
            supports_json_schema: true,
            supports_vision: false,
        };
        assert_eq!(
            evaluate_candidate(&no_tools, &req),
            Err(GuardRejection::MissingToolSupport)
        );
    }

    #[test]
    fn ema_calibrator_and_context_alerts_behave_accurately() {
        let mut cal = EmaTokenCalibrator::default();
        cal.observe(100, 120);
        assert_eq!(cal.calibrate(100), 120);

        let meter75 = ContextMeter {
            used_tokens: 75_000,
            max_tokens: 100_000,
            source: ContextUsageSource::Exact,
            provisional: false,
        };
        assert_eq!(meter75.alert(), ContextAlert::Warning75);

        let meter90 = ContextMeter {
            used_tokens: 91_000,
            max_tokens: 100_000,
            source: ContextUsageSource::Estimated,
            provisional: false,
        };
        assert_eq!(meter90.alert(), ContextAlert::Critical90);
    }
}
