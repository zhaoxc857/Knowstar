#[derive(Debug, Default)]
pub struct SseParser {
    buf: Vec<u8>,
    data_lines: Vec<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut events = Vec::new();

        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line_bytes: Vec<u8> = self.buf.drain(..=pos).collect();
            // Pop trailing '\n'
            line_bytes.pop();
            // Strip optional '\r'
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes);
            if let Some(ev) = self.process_line(&line) {
                events.push(ev);
            }
        }

        events
    }

    pub fn finish(&mut self) -> Vec<String> {
        let mut events = Vec::new();
        if !self.buf.is_empty() {
            let mut line_bytes = std::mem::take(&mut self.buf);
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes);
            if let Some(ev) = self.process_line(&line) {
                events.push(ev);
            }
        }
        if !self.data_lines.is_empty() {
            events.push(self.data_lines.join("\n"));
            self.data_lines.clear();
        }
        events
    }

    fn process_line(&mut self, line: &str) -> Option<String> {
        if line.is_empty() {
            if self.data_lines.is_empty() {
                return None;
            }
            let payload = self.data_lines.join("\n");
            self.data_lines.clear();
            return Some(payload);
        }

        if line.starts_with(':') {
            return None;
        }

        if let Some(rest) = line.strip_prefix("data:") {
            let value = rest.strip_prefix(' ').unwrap_or(rest);
            self.data_lines.push(value.to_string());
        }

        None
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
}
