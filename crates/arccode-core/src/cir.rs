//! Canonical Intermediate Representation (CIR) for provider-agnostic chat history.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::commands::WorkMode;

/// Provider-agnostic message role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// Structured content block inside a [`CirMessage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Reasoning {
        text: String,
    },
    ToolCall {
        id: String,
        name: String,
        args_json: String,
    },
    ToolResult {
        call_id: String,
        content: String,
        is_error: bool,
        /// `true` once old payload bytes were evicted from RAM during compaction.
        #[serde(default)]
        evicted: bool,
    },
}

impl ContentBlock {
    /// Rough character-based token heuristic (~4 chars/token) for pure core sizing.
    pub fn approx_tokens(&self) -> usize {
        let chars = match self {
            Self::Text { text } | Self::Reasoning { text } => text.len(),
            Self::ToolCall {
                id,
                name,
                args_json,
            } => id.len() + name.len() + args_json.len(),
            Self::ToolResult {
                call_id, content, ..
            } => call_id.len() + content.len(),
        };
        chars.div_ceil(4).max(1)
    }
}

/// Single conversation turn/entry in CIR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CirMessage {
    /// Monotonic message identifier within the session.
    pub id: u64,
    /// Message role.
    pub role: Role,
    /// Structured content blocks.
    pub blocks: Vec<ContentBlock>,
    /// Token estimate cached for budgeting and compaction.
    pub estimated_tokens: usize,
    /// Pinned messages (e.g. primary system prompt) are never evicted by compaction.
    #[serde(default)]
    pub pinned: bool,
}

/// Frozen session profile captured at session start (`session-profile-freeze`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionProfile {
    pub provider_id: String,
    pub model_id: String,
    pub account_id: String,
    pub work_mode: WorkMode,
    pub reasoning_effort: Option<String>,
}

/// Atomic accumulator for an in-flight streaming assistant turn.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StreamingTurnBuffer {
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<ContentBlock>,
}

/// Precomputed background compaction summary ready for instant swap at the 80% threshold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrecomputedCompaction {
    pub summary_text: String,
    pub covered_messages: usize,
    pub estimated_summary_tokens: usize,
}

/// Full provider-agnostic session state with sticky `session_id` and tool idempotency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CirSession {
    /// Sticky session identifier preserved across failovers to keep prompt caching intact.
    pub session_id: String,
    /// Profile frozen when the session began so global preset edits do not mutate active sessions.
    pub frozen_profile: SessionProfile,
    /// Ordered CIR conversation history.
    pub messages: Vec<CirMessage>,
    /// Completed `call_id`s to prevent duplicate tool execution across retries.
    pub completed_tool_call_ids: BTreeSet<String>,
    /// Partial streaming turn buffer; discarded cleanly if stream drops mid-`ToolCall`.
    pub streaming_buffer: Option<StreamingTurnBuffer>,
    /// Optional precomputed summary ready for instant compaction.
    pub precomputed_compaction: Option<PrecomputedCompaction>,
    next_message_id: u64,
}

impl CirSession {
    /// Creates a new CIR session with a sticky `session_id` and frozen profile.
    pub fn new(session_id: impl Into<String>, frozen_profile: SessionProfile) -> Self {
        Self {
            session_id: session_id.into(),
            frozen_profile,
            messages: Vec::new(),
            completed_tool_call_ids: BTreeSet::new(),
            streaming_buffer: None,
            precomputed_compaction: None,
            next_message_id: 1,
        }
    }

    /// Appends a finalized message to CIR history and returns its assigned ID.
    pub fn push_message(
        &mut self,
        role: Role,
        blocks: Vec<ContentBlock>,
        estimated_tokens: usize,
        pinned: bool,
    ) -> u64 {
        let id = self.next_message_id;
        self.next_message_id += 1;
        let tokens = if estimated_tokens == 0 {
            blocks.iter().map(ContentBlock::approx_tokens).sum()
        } else {
            estimated_tokens
        };
        self.messages.push(CirMessage {
            id,
            role,
            blocks,
            estimated_tokens: tokens,
            pinned,
        });
        id
    }

    /// Begins buffering an atomic streaming assistant turn.
    pub fn start_stream(&mut self) {
        self.streaming_buffer = Some(StreamingTurnBuffer::default());
    }

    /// Appends a text delta to the active streaming buffer.
    pub fn append_stream_text(&mut self, delta: &str) {
        if let Some(buf) = self.streaming_buffer.as_mut() {
            buf.text.push_str(delta);
        }
    }

    /// Appends a reasoning delta to the active streaming buffer.
    pub fn append_stream_reasoning(&mut self, delta: &str) {
        if let Some(buf) = self.streaming_buffer.as_mut() {
            buf.reasoning.push_str(delta);
        }
    }

    /// Pushes a complete parsed tool call to the active streaming buffer.
    pub fn push_stream_tool_call(&mut self, id: String, name: String, args_json: String) {
        if let Some(buf) = self.streaming_buffer.as_mut() {
            buf.tool_calls.push(ContentBlock::ToolCall {
                id,
                name,
                args_json,
            });
        }
    }

    /// Atomically commits the buffered streaming turn as an `Assistant` CIR message.
    pub fn commit_stream(&mut self, estimated_tokens: usize) -> Option<u64> {
        let buf = self.streaming_buffer.take()?;
        let mut blocks = Vec::new();
        if !buf.reasoning.is_empty() {
            blocks.push(ContentBlock::Reasoning {
                text: buf.reasoning,
            });
        }
        if !buf.text.is_empty() {
            blocks.push(ContentBlock::Text { text: buf.text });
        }
        blocks.extend(buf.tool_calls);
        if blocks.is_empty() {
            return None;
        }
        Some(self.push_message(Role::Assistant, blocks, estimated_tokens, false))
    }

    /// Discards any incomplete streaming accumulator on mid-stream failure.
    pub fn discard_partial_stream(&mut self) {
        self.streaming_buffer = None;
    }

    /// Records a tool call `call_id` as completed for idempotency.
    pub fn record_tool_completion(&mut self, call_id: impl Into<String>) -> bool {
        self.completed_tool_call_ids.insert(call_id.into())
    }

    /// Returns `true` if `call_id` was already executed.
    pub fn is_tool_call_completed(&self, call_id: &str) -> bool {
        self.completed_tool_call_ids.contains(call_id)
    }

    /// Sums estimated tokens across all messages currently in RAM.
    pub fn total_estimated_tokens(&self) -> usize {
        self.messages.iter().map(|m| m.estimated_tokens).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_profile() -> SessionProfile {
        SessionProfile {
            provider_id: String::from("ai_studio"),
            model_id: String::from("gemini-2.5-flash"),
            account_id: String::from("default"),
            work_mode: WorkMode::Build,
            reasoning_effort: None,
        }
    }

    #[test]
    fn streaming_commit_and_discard_preserve_cir_atomicity() {
        let mut session = CirSession::new("sess-sticky-01", sample_profile());
        session.push_message(
            Role::User,
            vec![ContentBlock::Text {
                text: String::from("Explain Cargo workspaces"),
            }],
            12,
            false,
        );

        session.start_stream();
        session.append_stream_text("Partial broken ");
        session.discard_partial_stream();
        assert_eq!(session.messages.len(), 1);
        assert_eq!(session.session_id, "sess-sticky-01");

        session.start_stream();
        session.append_stream_reasoning("Thinking...");
        session.append_stream_text("A Cargo workspace groups crates.");
        let msg_id = session.commit_stream(20).expect("commit stream");
        assert_eq!(msg_id, 2);
        assert_eq!(session.messages.len(), 2);
        assert_eq!(session.total_estimated_tokens(), 32);
    }

    #[test]
    fn tool_call_idempotency_tracks_completed_ids() {
        let mut session = CirSession::new("sess-sticky-02", sample_profile());
        assert!(!session.is_tool_call_completed("call_1"));
        assert!(session.record_tool_completion("call_1"));
        assert!(!session.record_tool_completion("call_1"));
        assert!(session.is_tool_call_completed("call_1"));
    }
}
