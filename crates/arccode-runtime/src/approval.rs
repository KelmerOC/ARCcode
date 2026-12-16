//! Safe Mode approval coordinator with `250 ms` anti-error dwell guard
//! and explicit cancellation of orphan `oneshot` channels on close / emergency stop.

use std::collections::HashMap;

use arccode_core::commands::WorkMode;
use arccode_core::ui_utils::ApprovalGuard;
use tokio::sync::oneshot;

/// Outcome of an inline/modal Safe Mode approval prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalDecision {
    pub approved: bool,
    pub reason: Option<String>,
}

/// Errors emitted while registering or resolving a pending approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalError {
    /// `WorkMode::Plan` blocks write/edit tool approvals by default.
    DeniedByPlanMode,
    /// `250 ms` anti-error dwell guard rejected premature Approve/Reject input.
    DwellGuardActive { remaining_ms: u64 },
    /// No pending approval matched `request_id`.
    UnknownRequest(String),
}

/// Manages pending `tokio::sync::oneshot` approval channels cleanly.
#[derive(Debug, Default)]
pub struct ApprovalCoordinator {
    pending: HashMap<String, oneshot::Sender<ApprovalDecision>>,
    guard: ApprovalGuard,
}

impl ApprovalCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of currently pending approval prompts.
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Opens an approval request, immediately rejecting write tools in `WorkMode::Plan`.
    pub fn request_approval(
        &mut self,
        request_id: impl Into<String>,
        is_write_action: bool,
        work_mode: WorkMode,
        now_ms: u64,
    ) -> Result<oneshot::Receiver<ApprovalDecision>, ApprovalError> {
        if !work_mode.allows_write_tools() && is_write_action {
            return Err(ApprovalError::DeniedByPlanMode);
        }
        let id = request_id.into();
        let (tx, rx) = oneshot::channel();
        self.pending.insert(id, tx);
        self.guard.on_item_changed(now_ms);
        Ok(rx)
    }

    /// Resolves a pending approval request after verifying the `250 ms` dwell guard.
    pub fn decide(
        &mut self,
        request_id: &str,
        decision: ApprovalDecision,
        now_ms: u64,
    ) -> Result<(), ApprovalError> {
        if !self.guard.can_decide(now_ms) {
            return Err(ApprovalError::DwellGuardActive {
                remaining_ms: self.guard.min_dwell_ms,
            });
        }
        let tx = self
            .pending
            .remove(request_id)
            .ok_or_else(|| ApprovalError::UnknownRequest(request_id.to_string()))?;
        let _ = tx.send(decision);
        Ok(())
    }

    /// Explicitly cancels and drops all pending `oneshot` channels so no task leaks.
    pub fn cancel_all(&mut self) -> usize {
        let count = self.pending.len();
        self.pending.clear();
        count
    }
}
