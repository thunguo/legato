/// One parsed Server-Sent Event frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
}

/// Chunk-safe incremental SSE parser handling arbitrary TCP splits, `\r\n`,
/// comments (`: ping`), and multi-line `data:` fields without panicking.
#[derive(Debug, Default)]
pub struct SseParser {
    buf: String,
    current_event: Option<String>,
    current_data: Vec<String>,
}

impl SseParser {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a chunk of UTF-8 bytes and return all completed SSE frames.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseFrame> {
        let text = String::from_utf8_lossy(chunk);
        self.buf.push_str(&text);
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
        let mut out = Vec::new();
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
}
