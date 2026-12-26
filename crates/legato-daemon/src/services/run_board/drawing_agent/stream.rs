//! Frame only the outer objects. Let serde_json validate them, once per object,
//! without re-parsing a growing HTML/SVG string on every Codex delta.
use super::DRAW_RPC_BYTES;
use serde_json::Value;

#[derive(Debug, Default)]
pub(super) struct Stream {
    buf: String,
    depth: usize,
    quoted: bool,
    escaped: bool,
    discard_line: bool,
}

impl Stream {
    pub(super) fn push(&mut self, text: &str, finished: bool) -> Vec<Result<Value, String>> {
        let mut out = Vec::new();
        for c in text.chars() {
            if self.discard_line {
                self.discard_line = c != '\n';
                continue;
            }
            if self.buf.is_empty() && c.is_whitespace() {
                continue;
            }
            if self.buf.len() + c.len_utf8() > DRAW_RPC_BYTES as usize {
                *self = Self::default();
                self.discard_line = c != '\n';
                out.push(Err("绘图 JSON 超过大小限制".into()));
                continue;
            }
            // Recover at the next JSONL record if the previous line was
            // missing a closing brace. A nested object follows ':', '[' or ','.
            if c == '{' && self.depth > 0 && !self.quoted {
                let prev = self.buf.trim_end();
                if !prev.ends_with([':', '[', ',']) && self.buf[prev.len()..].contains('\n') {
                    self.flush(&mut out);
                }
            }
            self.buf.push(c);
            if !self.buf.starts_with('{') {
                if c == '\n' {
                    self.flush(&mut out);
                }
                continue;
            }
            match c {
                '\n' if self.quoted => self.flush(&mut out), // unescaped newline
                _ if self.escaped => self.escaped = false,
                '\\' if self.quoted => self.escaped = true,
                '"' => self.quoted = !self.quoted,
                _ if self.quoted => (),
                '{' => self.depth += 1,
                '}' => {
                    self.depth -= 1;
                    if self.depth == 0 {
                        self.flush(&mut out);
                    }
                }
                _ => (),
            }
        }
        if finished {
            self.flush(&mut out);
            self.discard_line = false;
        }
        out
    }

    fn flush(&mut self, out: &mut Vec<Result<Value, String>>) {
        let s = self.buf.trim();
        if !matches!(s, "" | "```" | "```json" | "```jsonl") {
            match serde_json::from_str::<Value>(s) {
                Ok(v) if v.is_object() => out.push(Ok(v)),
                Ok(_) => out.push(Err("每条绘图指令必须是 JSON 对象".into())),
                Err(e) => {
                    out.push(Err(format!(
                        "无效 JSON（第 {} 行第 {} 列）",
                        e.line(),
                        e.column()
                    )));
                    // A dangling ':', '[' or ',' can swallow the next record.
                    // Only after the outer parse failed, try the final standalone
                    // JSONL line. Never search within a string or nested payload.
                    if self.depth > 0
                        && let Some((_, line)) = s.rsplit_once('\n')
                        && line.starts_with('{')
                        && let Ok(Value::Object(fields)) = serde_json::from_str(line)
                        && !fields.is_empty()
                        && fields
                            .keys()
                            .all(|k| matches!(k.as_str(), "layout" | "components"))
                    {
                        out.push(Ok(Value::Object(fields)));
                    }
                }
            }
        }
        self.buf.clear();
        self.depth = 0;
        self.quoted = false;
        self.escaped = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn streams_at_every_character_boundary_including_escaped_svg() {
        let a =
            json!({"components":{"art":{"data":{"body":r#"<svg title="进度 } { \\ "></svg>"#}}}});
        let b = json!({"components":{"scan":{"data":{"value":42}}}});
        let input = format!("```jsonl\r\n{a:#}\n{b}\r\n```");
        for (i, _) in input.char_indices() {
            let mut stream = Stream::default();
            let mut got = stream.push(&input[..i], false);
            got.extend(stream.push(&input[i..], false));
            assert_eq!(got, [Ok(a.clone()), Ok(b.clone())]);
            assert!(stream.push("", true).is_empty());
        }
        let mut stream = Stream::default();
        assert_eq!(stream.push(&format!("{a}{b}"), false), [Ok(a), Ok(b)]);
    }

    #[test]
    fn malformed_or_truncated_input_does_not_consume_the_next_record() {
        for bad in [
            "{oops}",
            r#"{"layout":"bad""#,
            r#"{"layout":"broken"#,
            "[]",
            "comment",
        ] {
            let mut stream = Stream::default();
            let results = stream.push(&format!("{bad}\n{{\"layout\":\"ok\"}}"), false);
            assert_eq!(results.len(), 2, "{bad}");
            assert!(results[0].is_err());
            assert_eq!(results[1], Ok(json!({"layout":"ok"})));
        }
        let mut stream = Stream::default();
        assert!(stream.push("{\"layout\":", false).is_empty());
        assert!(matches!(stream.push("", true).as_slice(), [Err(_)]));
        assert!(stream.push("", true).is_empty());
    }

    #[test]
    fn ambiguous_new_line_is_a_record_only_after_outer_parse_failure() {
        let next = json!({"layout":"ok"});
        for prefix in [
            r#"{"layout":"#,
            r#"{"layout":"x","#,
            r#"{"layout":{"row":["#,
        ] {
            let mut stream = Stream::default();
            assert!(stream.push(&format!("{prefix}\n{next}"), false).is_empty());
            let got = stream.push("", true);
            assert!(matches!(&got[..], [Err(_), Ok(value)] if value == &next));
            let got = Stream::default().push(&format!("{prefix}\n{next}\n{next}"), true);
            assert!(matches!(&got[..], [Err(_), Ok(a), Ok(b)] if a == &next && b == &next));
        }
        let mut stream = Stream::default();
        assert!(
            stream
                .push(&format!("{{\"data\":\n{next}"), false)
                .is_empty()
        );
        assert_eq!(stream.push("\n}", true), [Ok(json!({"data":next}))]);
        for tail in [
            r#"{"body":"not a patch"}"#,
            r#""{\"layout\":\"ok\"}""#,
            r#"text {"layout":"ok"}"#,
        ] {
            let got = Stream::default().push(&format!("{{\"layout\":\n{tail}"), true);
            assert!(matches!(&got[..], [Err(_)]));
        }
    }

    #[test]
    fn oversized_record_is_discarded_through_the_next_newline() {
        let mut stream = Stream::default();
        let data = "x".repeat(DRAW_RPC_BYTES as usize);
        assert!(stream.push("{\"x\":\"", false).is_empty());
        assert!(matches!(stream.push(&data, false).as_slice(), [Err(_)]));
        assert_eq!(stream.push("\"}\n{}\n", true), [Ok(json!({}))]);
    }
}
