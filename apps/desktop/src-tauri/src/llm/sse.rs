use crate::error::{AppError, AppResult};

pub const MAX_SSE_BUFFER_BYTES: usize = 32 * 1024 * 1024;

/// Inspects the first non-whitespace byte of an incoming stream chunk (skipping an optional
/// UTF-8 BOM) to determine whether an upstream endpoint returned a plain JSON object body
/// instead of an SSE stream. Returns `None` if the slice contains only whitespace/BOM.
pub fn looks_like_json_body(chunk: &[u8]) -> Option<bool> {
    let trimmed = chunk.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(chunk);
    for &b in trimmed {
        if b.is_ascii_whitespace() {
            continue;
        }
        return Some(b == b'{');
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Debug)]
pub struct SseParser {
    buf: Vec<u8>,
    cursor: usize,
    max_buffer_bytes: usize,
    current_event: Option<String>,
    data_lines: Vec<String>,
    data_bytes: usize,
}

impl Default for SseParser {
    fn default() -> Self {
        Self {
            buf: Vec::new(),
            cursor: 0,
            max_buffer_bytes: MAX_SSE_BUFFER_BYTES,
            current_event: None,
            data_lines: Vec::new(),
            data_bytes: 0,
        }
    }
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_buffer_bytes(max_buffer_bytes: usize) -> Self {
        Self {
            max_buffer_bytes: max_buffer_bytes.max(1),
            ..Self::default()
        }
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.push_events(chunk)
            .into_iter()
            .map(|e| e.data)
            .collect()
    }

    pub fn try_push(&mut self, chunk: &[u8]) -> AppResult<Vec<String>> {
        Ok(self
            .try_push_events(chunk)?
            .into_iter()
            .map(|e| e.data)
            .collect())
    }

    pub fn finish(&mut self) -> Vec<String> {
        self.finish_events()
            .into_iter()
            .map(|e| e.data)
            .collect()
    }

    pub fn push_events(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.try_push_events(chunk).unwrap_or_default()
    }

    pub fn try_push_events(&mut self, chunk: &[u8]) -> AppResult<Vec<SseEvent>> {
        let unread = self.buf.len().saturating_sub(self.cursor);
        if unread.saturating_add(chunk.len()) > self.max_buffer_bytes {
            self.reset_state();
            return Err(AppError::http(format!(
                "SSE stream buffer exceeded {} byte limit",
                self.max_buffer_bytes
            )));
        }

        self.buf.extend_from_slice(chunk);
        let mut events = Vec::new();

        while let Some(rel_pos) = self.buf[self.cursor..].iter().position(|&b| b == b'\n') {
            let line_start = self.cursor;
            let line_end = line_start + rel_pos;
            let slice_end = if line_end > line_start && self.buf[line_end - 1] == b'\r' {
                line_end - 1
            } else {
                line_end
            };
            self.cursor = line_end + 1;

            let line_res = Self::process_line_bytes(
                &mut self.current_event,
                &mut self.data_lines,
                &mut self.data_bytes,
                self.max_buffer_bytes,
                &self.buf[line_start..slice_end],
            );
            match line_res {
                Ok(Some(ev)) => events.push(ev),
                Ok(None) => {}
                Err(err) => {
                    self.reset_state();
                    return Err(err);
                }
            }
        }

        if self.cursor >= self.buf.len() {
            self.buf.clear();
            self.cursor = 0;
        } else if self.cursor >= 4096 && self.cursor * 2 >= self.buf.len() {
            let rem = self.buf.len() - self.cursor;
            self.buf.copy_within(self.cursor.., 0);
            self.buf.truncate(rem);
            self.cursor = 0;
        }

        Ok(events)
    }

    pub fn finish_events(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if self.cursor < self.buf.len() {
            let mut slice_end = self.buf.len();
            if slice_end > self.cursor && self.buf[slice_end - 1] == b'\r' {
                slice_end -= 1;
            }
            if let Ok(Some(ev)) = Self::process_line_bytes(
                &mut self.current_event,
                &mut self.data_lines,
                &mut self.data_bytes,
                self.max_buffer_bytes,
                &self.buf[self.cursor..slice_end],
            ) {
                events.push(ev);
            }
        }
        self.buf.clear();
        self.cursor = 0;

        if !self.data_lines.is_empty() {
            self.data_bytes = 0;
            events.push(SseEvent {
                event: self.current_event.take(),
                data: std::mem::take(&mut self.data_lines).join("\n"),
            });
        } else {
            self.current_event = None;
            self.data_bytes = 0;
        }
        events
    }

    fn reset_state(&mut self) {
        self.buf.clear();
        self.cursor = 0;
        self.current_event = None;
        self.data_lines.clear();
        self.data_bytes = 0;
    }

    fn process_line_bytes(
        current_event: &mut Option<String>,
        data_lines: &mut Vec<String>,
        data_bytes: &mut usize,
        max_buffer_bytes: usize,
        line_bytes: &[u8],
    ) -> AppResult<Option<SseEvent>> {
        let line = String::from_utf8_lossy(line_bytes);
        if line.is_empty() {
            if data_lines.is_empty() {
                *current_event = None;
                *data_bytes = 0;
                return Ok(None);
            }
            let payload = std::mem::take(data_lines).join("\n");
            let event = current_event.take();
            *data_bytes = 0;
            return Ok(Some(SseEvent {
                event,
                data: payload,
            }));
        }

        if line.starts_with(':') {
            return Ok(None);
        }

        if let Some(rest) = line.strip_prefix("event:") {
            let value = rest.strip_prefix(' ').unwrap_or(rest);
            if value.len() > max_buffer_bytes {
                return Err(AppError::http(format!(
                    "SSE event name exceeded {max_buffer_bytes} byte limit"
                )));
            }
            *current_event = Some(value.to_string());
        } else if let Some(rest) = line.strip_prefix("data:") {
            let value = rest.strip_prefix(' ').unwrap_or(rest);
            let sep = usize::from(!data_lines.is_empty());
            let next_bytes = data_bytes.saturating_add(value.len()).saturating_add(sep);
            if next_bytes > max_buffer_bytes {
                return Err(AppError::http(format!(
                    "SSE event payload exceeded {max_buffer_bytes} byte limit"
                )));
            }
            *data_bytes = next_bytes;
            data_lines.push(value.to_string());
        }

        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_arbitrary_byte_splits_and_crlf() {
        let raw = b": keepalive\r\ndata: {\"a\":1}\r\n\r\ndata: {\"b\":2}\ndata: line2\n\ndata: [DONE]\r\n\r\n";
        let mut parser = SseParser::new();
        let mut out = Vec::new();

        // Feed 1 byte at a time
        for byte in raw {
            out.extend(parser.push(&[*byte]));
        }
        out.extend(parser.finish());

        assert_eq!(out, vec!["{\"a\":1}", "{\"b\":2}\nline2", "[DONE]"]);
    }

    #[test]
    fn preserves_split_multibyte_utf8_across_chunks() {
        let payload = "data: 你好世界🚀\n\n".as_bytes();
        // Split right inside multi-byte UTF-8 sequences
        let mut parser = SseParser::new();
        let mut out = Vec::new();

        for i in (0..payload.len()).step_by(2) {
            let end = (i + 2).min(payload.len());
            out.extend(parser.push(&payload[i..end]));
        }
        out.extend(parser.finish());

        assert_eq!(out, vec!["你好世界🚀"]);
    }

    #[test]
    fn finish_flushes_unterminated_event() {
        let mut parser = SseParser::new();
        assert!(parser.push(b"data: partial").is_empty());
        assert_eq!(parser.finish(), vec!["partial"]);
    }

    #[test]
    fn parses_named_sse_events_and_resets_between_events() {
        let raw = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\"}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\"}\n\n",
            "data: {\"unnamed\":true}\n\n",
        );
        let mut parser = SseParser::new();
        let mut out = parser.push_events(raw.as_bytes());
        out.extend(parser.finish_events());

        assert_eq!(
            out,
            vec![
                SseEvent {
                    event: Some("message_start".to_string()),
                    data: "{\"type\":\"message_start\"}".to_string(),
                },
                SseEvent {
                    event: Some("content_block_delta".to_string()),
                    data: "{\"type\":\"content_block_delta\"}".to_string(),
                },
                SseEvent {
                    event: None,
                    data: "{\"unnamed\":true}".to_string(),
                },
            ]
        );
    }

    #[test]
    fn enforces_max_buffer_cap_and_compacts_cursor_cleanly() {
        let mut capped = SseParser::with_max_buffer_bytes(64);
        let err = capped
            .try_push(b"data: 0123456789012345678901234567890123456789012345678901234567890123456789")
            .unwrap_err();
        assert_eq!(err.code, "http");

        // Multi-line data flood without blank line dispatch also trips cap
        let mut multiline_capped = SseParser::with_max_buffer_bytes(32);
        assert!(multiline_capped.try_push(b"data: 1234567890123456\n").unwrap().is_empty());
        let err2 = multiline_capped
            .try_push(b"data: 12345678901234567890\n")
            .unwrap_err();
        assert_eq!(err2.code, "http");

        // Compaction across >4 KiB buffer preserves trailing partial line
        let mut parser = SseParser::new();
        let mut big = Vec::new();
        for i in 0..200 {
            big.extend_from_slice(format!("data: item-{i}-padding- text\n\n").as_bytes());
        }
        big.extend_from_slice(b"data: trailing-part");
        let mut items = parser.try_push(&big).unwrap();
        assert_eq!(items.len(), 200);
        items.extend(parser.try_push(b"-complete\n\n").unwrap());
        assert_eq!(items.len(), 201);
        assert_eq!(items.last().unwrap(), "trailing-part-complete");
    }

    #[test]
    fn looks_like_json_body_detects_json_vs_sse_and_ignores_leading_bom_whitespace() {
        assert_eq!(looks_like_json_body(b"   \r\n\t "), None);
        assert_eq!(looks_like_json_body(b"\xEF\xBB\xBF  {\"choices\":[]}"), Some(true));
        assert_eq!(looks_like_json_body(b"{\"error\":{}}"), Some(true));
        assert_eq!(looks_like_json_body(b"data: {\"choices\":[]}\n\n"), Some(false));
        assert_eq!(looks_like_json_body(b": keepalive\n\n"), Some(false));
        assert_eq!(looks_like_json_body(b"event: message_start\n"), Some(false));
    }
}
