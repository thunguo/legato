/// One parsed Server-Sent Event frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
}

/// Chunk-safe incremental SSE parser handling arbitrary TCP splits (including multi-byte
/// UTF-8 sequences split across chunks), `\r\n`, comments (`: ping`), and multi-line `data:`
/// fields without panicking or corrupting CJK/Emoji characters.
#[derive(Debug, Default)]
pub struct SseParser {
    raw_buf: Vec<u8>,
    buf: String,
    current_event: Option<String>,
    current_data: Vec<String>,
}

impl SseParser {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn decode_utf8_prefix(&mut self) {
        loop {
            match std::str::from_utf8(&self.raw_buf) {
                Ok(valid) => {
                    self.buf.push_str(valid);
                    self.raw_buf.clear();
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        if let Ok(prefix) = std::str::from_utf8(&self.raw_buf[..valid_up_to]) {
                            self.buf.push_str(prefix);
                        }
                        self.raw_buf.drain(..valid_up_to);
                    }
                    if let Some(invalid_len) = err.error_len() {
                        self.buf.push('\u{FFFD}');
                        self.raw_buf.drain(..invalid_len);
                    } else {
                        // Incomplete multi-byte UTF-8 character at chunk boundary; hold for next push.
                        break;
                    }
                }
            }
        }
    }

    /// Feed a chunk of UTF-8 bytes and return all completed SSE frames.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseFrame> {
        self.raw_buf.extend_from_slice(chunk);
        self.decode_utf8_prefix();
        let mut out = Vec::new();
        while let Some(pos) = self.buf.find('\n') {
            let line = self.buf[..pos].trim_end_matches('\r').to_owned();
            self.buf.drain(..=pos);
            self.process_line(&line, &mut out);
        }
        out
    }

    /// Flush any remaining buffered event when the upstream stream closes.
    pub fn finish(&mut self) -> Vec<SseFrame> {
        if !self.raw_buf.is_empty() {
            let rem = std::mem::take(&mut self.raw_buf);
            self.buf.push_str(&String::from_utf8_lossy(&rem));
        }
        let mut out = Vec::new();
        while let Some(pos) = self.buf.find('\n') {
            let line = self.buf[..pos].trim_end_matches('\r').to_owned();
            self.buf.drain(..=pos);
            self.process_line(&line, &mut out);
        }
        if !self.buf.is_empty() {
            let tail = std::mem::take(&mut self.buf);
            let line = tail.trim_end_matches('\r');
            self.process_line(line, &mut out);
        }
        self.flush_event(&mut out);
        out
    }

    fn process_line(&mut self, line: &str, out: &mut Vec<SseFrame>) {
        if line.is_empty() {
            self.flush_event(out);
            return;
        }
        if line.starts_with(':') {
            return;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            self.current_event = Some(rest.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix("data:") {
            let payload = rest.strip_prefix(' ').unwrap_or(rest);
            self.current_data.push(payload.to_owned());
        }
    }

    fn flush_event(&mut self, out: &mut Vec<SseFrame>) {
        if self.current_data.is_empty() && self.current_event.is_none() {
            return;
        }
        let event = self.current_event.take();
        let data = std::mem::take(&mut self.current_data).join("\n");
        if !data.is_empty() || event.is_some() {
            out.push(SseFrame { event, data });
        }
    }
}

/// Format an SSE frame with an optional `event:` line and multi-line safe `data:` lines.
#[must_use]
pub fn format_sse(event: Option<&str>, data: &str) -> String {
    let mut out = String::new();
    if let Some(ev) = event {
        out.push_str("event: ");
        out.push_str(ev);
        out.push('\n');
    }
    for line in data.split('\n') {
        out.push_str("data: ");
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_split_chunks_crlf_comments_and_multiline_data() {
        let mut parser = SseParser::new();
        let raw = b": keep-alive\r\nevent: content_block_delta\r\ndata: {\"a\":1}\r\ndata: {\"b\":2}\r\n\r\ndata: [DONE]\n\n";
        let mut frames = Vec::new();
        // Feed 3 bytes at a time to stress arbitrary TCP splits.
        for piece in raw.chunks(3) {
            frames.extend(parser.push(piece));
        }
        frames.extend(parser.finish());
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].event.as_deref(), Some("content_block_delta"));
        assert_eq!(frames[0].data, "{\"a\":1}\n{\"b\":2}");
        assert_eq!(frames[1].event, None);
        assert_eq!(frames[1].data, "[DONE]");
    }

    #[test]
    fn preserves_multibyte_utf8_cjk_and_emoji_split_byte_by_byte() {
        let mut parser = SseParser::new();
        let payload = "data: {\"text\":\"你好世界🚀✨并发工具测试\"}\n\n";
        let mut frames = Vec::new();
        // Feed 1 byte at a time to split every 3-byte CJK and 4-byte emoji across chunks.
        for b in payload.as_bytes().chunks(1) {
            frames.extend(parser.push(b));
        }
        frames.extend(parser.finish());
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].data, "{\"text\":\"你好世界🚀✨并发工具测试\"}");
        assert!(!frames[0].data.contains('\u{FFFD}'));
    }
}
