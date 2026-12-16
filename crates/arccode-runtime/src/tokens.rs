//! Local BPE token estimator via `tiktoken-rs 0.12.1` + EMA calibration.

use arccode_core::cir::{CirMessage, ContentBlock};
use arccode_core::guard::EmaTokenCalibrator;
use tiktoken_rs::o200k_base_singleton;

/// Estimates prompt/message token counts locally when providers omit `usage`.
#[derive(Debug, Clone, Default)]
pub struct TokenEstimator {
    calibrator: EmaTokenCalibrator,
}

impl TokenEstimator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Counts BPE tokens for `text` using the `o200k_base` singleton and applies EMA calibration.
    pub fn estimate_text(&self, text: &str) -> usize {
        if text.is_empty() {
            return 0;
        }
        let raw = o200k_base_singleton()
            .encode_with_special_tokens(text)
            .len();
        self.calibrator.calibrate(raw).max(1)
    }

    /// Estimates total tokens across CIR messages.
    pub fn estimate_cir_messages(&self, messages: &[CirMessage]) -> usize {
        messages
            .iter()
            .map(|msg| {
                let block_tokens: usize = msg
                    .blocks
                    .iter()
                    .map(|b| match b {
                        ContentBlock::Text { text } | ContentBlock::Reasoning { text } => {
                            self.estimate_text(text)
                        }
                        ContentBlock::ToolCall {
                            id,
                            name,
                            args_json,
                        } => {
                            self.estimate_text(id)
                                + self.estimate_text(name)
                                + self.estimate_text(args_json)
                        }
                        ContentBlock::ToolResult {
                            call_id,
                            content,
                            evicted,
                            ..
                        } => {
                            if *evicted {
                                self.estimate_text(call_id)
                            } else {
                                self.estimate_text(call_id) + self.estimate_text(content)
                            }
                        }
                    })
                    .sum();
                block_tokens + 4 // per-message framing overhead
            })
            .sum()
    }

    /// Updates EMA calibration using a provider-reported `usage` observation.
    pub fn observe_actual(&mut self, estimated: usize, actual: usize) {
        self.calibrator.observe(estimated, actual);
    }
}
