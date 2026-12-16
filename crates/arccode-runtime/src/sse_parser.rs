//! Incremental SSE parser with split-TCP UTF-8 reassembly, keepalive detection,
//! and embedded `HTTP 200 OK` error inspection.

use arccode_core::router::detect_embedded_200_error;

/// Parsed SSE frame emitted by [`SseParser::push_bytes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseItem {
    /// Comment keepalive line (e.g. `: keepalive` during `<think>`).
    Keepalive,
    /// Structured SSE event with optional `event:` type and joined `data:` payload.
    Event {
        event_type: Option<String>,
        data: String,
    },
}

/// Incremental SSE parser resilient to UTF-8 multi-byte characters split across chunks.
#[derive(Debug, Default)]
pub struct SseParser {
    byte_buf: Vec<u8>,
    text_buf: String,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Pushes raw TCP/HTTP bytes and returns any complete SSE items decoded so far.
    pub fn push_bytes(&mut self, chunk: &[u8]) -> Vec<SseItem> {
        self.byte_buf.extend_from_slice(chunk);

        let valid_len = match std::str::from_utf8(&self.byte_buf) {
            Ok(s) => {
                self.text_buf.push_str(&s.replace("\r\n", "\n"));
                self.byte_buf.len()
            }
            Err(err) => {
                let up_to = err.valid_up_to();
                if up_to > 0 {
                    // `up_to` is guaranteed by `Utf8Error::valid_up_to` to be valid UTF-8.
                    if let Ok(valid_prefix) = std::str::from_utf8(&self.byte_buf[..up_to]) {
                        self.text_buf.push_str(&valid_prefix.replace("\r\n", "\n"));
                    }
                }
                if let Some(invalid_len) = err.error_len() {
                    // Skip genuinely invalid UTF-8 byte sequence rather than stalling forever.
                    self.text_buf.push('\u{FFFD}');
                    up_to + invalid_len
                } else {
                    // Incomplete multi-byte UTF-8 sequence at end of chunk: wait for next chunk.
                    up_to
                }
            }
        };

        if valid_len > 0 {
            self.byte_buf.drain(..valid_len);
        }

        let mut items = Vec::new();
        while let Some(sep_idx) = self.text_buf.find("\n\n") {
            let block = self.text_buf[..sep_idx].to_string();
            self.text_buf.drain(..sep_idx + 2);
            if let Some(item) = parse_sse_block(&block) {
                items.push(item);
            }
        }

        // Also surface standalone keepalive comment lines immediately if terminated by `\n`.
        if self.text_buf.starts_with(':')
            && let Some(nl_idx) = self.text_buf.find('\n')
        {
            let rest_empty = self.text_buf[..nl_idx].trim_start_matches(':').is_empty()
                || self.text_buf[..nl_idx].starts_with(':');
            if rest_empty {
                self.text_buf.drain(..nl_idx + 1);
                items.push(SseItem::Keepalive);
            }
        }

        items
    }

    /// Flushes any trailing buffered frame on EOF.
    pub fn finish(&mut self) -> Vec<SseItem> {
        let mut items = Vec::new();
        if !self.byte_buf.is_empty() {
            let lossy = String::from_utf8_lossy(&self.byte_buf).replace("\r\n", "\n");
            self.text_buf.push_str(&lossy);
            self.byte_buf.clear();
        }
        let remainder = std::mem::take(&mut self.text_buf);
        if !remainder.trim().is_empty()
            && let Some(item) = parse_sse_block(&remainder)
        {
            items.push(item);
        }
        items
    }
}

fn parse_sse_block(block: &str) -> Option<SseItem> {
    let mut event_type: Option<String> = None;
    let mut data_lines: Vec<String> = Vec::new();
    let mut saw_comment = false;

    for line in block.lines() {
        if line.is_empty() {
            continue;
        }
        if line.starts_with(':') {
            saw_comment = true;
            continue;
        }
        if let Some(val) = line.strip_prefix("event:") {
            event_type = Some(val.trim().to_string());
        } else if let Some(val) = line.strip_prefix("data:") {
            data_lines.push(val.strip_prefix(' ').unwrap_or(val).to_string());
        }
    }

    if !data_lines.is_empty() {
        Some(SseItem::Event {
            event_type,
            data: data_lines.join("\n"),
        })
    } else if saw_comment {
        Some(SseItem::Keepalive)
    } else {
        None
    }
}

/// Inspects a JSON SSE data payload for an embedded HTTP 200 error.
pub fn inspect_sse_json_error(data: &str) -> Option<(String, String)> {
    let parsed: serde_json::Value = serde_json::from_str(data).ok()?;
    detect_embedded_200_error(&parsed)
}
