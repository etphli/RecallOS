use crate::CodexError;

/// Streams the first string field of the structured response. JSON operators and
/// escape fragments stay buffered until they can be decoded as complete text.
#[derive(Default)]
pub(crate) struct MessageStream {
    pending: String,
    state: State,
}

#[derive(Default)]
enum State {
    #[default]
    Opening,
    Reading,
    Finished,
}

impl MessageStream {
    pub(crate) fn feed(&mut self, delta: &str) -> Result<String, CodexError> {
        if matches!(self.state, State::Finished) {
            return Ok(String::new());
        }
        self.pending.push_str(delta);
        if matches!(self.state, State::Opening) {
            let mut opening = self.pending.trim_start();
            for expected in ["{", "\"message\"", ":", "\""] {
                if expected.starts_with(opening) && opening.len() < expected.len() {
                    return Ok(String::new());
                }
                let Some(rest) = opening.strip_prefix(expected) else {
                    self.state = State::Finished;
                    self.pending.clear();
                    return Ok(String::new());
                };
                opening = if expected == "\"" {
                    rest
                } else {
                    rest.trim_start()
                };
            }
            let consumed = self.pending.len() - opening.len();
            self.pending.drain(..consumed);
            self.state = State::Reading;
        }

        let bytes = self.pending.as_bytes();
        let mut end = 0;
        while end < bytes.len() {
            match bytes[end] {
                b'"' => {
                    self.state = State::Finished;
                    break;
                }
                b'\\' => {
                    let Some(&escape) = bytes.get(end + 1) else {
                        break;
                    };
                    let len = if escape == b'u' {
                        let Some(unit) = bytes.get(end + 2..end + 6) else {
                            break;
                        };
                        let hex =
                            std::str::from_utf8(unit).map_err(|_| CodexError::InvalidProposal)?;
                        let code = u16::from_str_radix(hex, 16)
                            .map_err(|_| CodexError::InvalidProposal)?;
                        if (0xd800..=0xdbff).contains(&code) {
                            12
                        } else {
                            6
                        }
                    } else {
                        2
                    };
                    if bytes.len() - end < len {
                        break;
                    }
                    end += len;
                }
                _ => end += 1,
            }
        }
        let decoded = serde_json::from_str(&format!("\"{}\"", &self.pending[..end]))
            .map_err(|_| CodexError::InvalidProposal)?;
        if matches!(self.state, State::Finished) {
            self.pending.clear();
        } else {
            self.pending.drain(..end);
        }
        Ok(decoded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_incremental_text_and_handles_escape_boundaries() {
        let mut stream = MessageStream::default();
        assert!(stream.feed(r#"  { "mess"#).unwrap().is_empty());
        assert_eq!(stream.feed(r#"age" : "  Héllo\uD83"#).unwrap(), "  Héllo");
        assert!(stream.feed(r#"C\uDF"#).unwrap().is_empty());
        assert_eq!(
            stream.feed(r#"0D and \n\"hi\""#).unwrap(),
            "🌍 and \n\"hi\""
        );
        assert_eq!(
            stream
                .feed(r#"!", "operations":[{"op":"archive_node"}]}"#)
                .unwrap(),
            "!"
        );
    }
}
