//! Incremental bounded framing before JSON parsing. Never use an unbounded
//! `read_line` on provider output: an unterminated line could exhaust memory.
use crate::protocol::{ProtocolError, MAX_FRAME_BYTES};

#[derive(Debug, Default)]
pub struct JsonLineDecoder {
    pending: Vec<u8>,
    failed: bool,
}

impl JsonLineDecoder {
    /// Accept arbitrary byte boundaries, including splits inside UTF-8 sequences.
    /// A framing failure poisons this decoder; reconnect with a new instance.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, ProtocolError> {
        if self.failed {
            return Err(ProtocolError::InvalidFrame);
        }
        let mut frames = Vec::new();
        for segment in bytes.split_inclusive(|byte| *byte == b'\n') {
            let terminated = segment.last() == Some(&b'\n');
            let content = if terminated {
                &segment[..segment.len() - 1]
            } else {
                segment
            };
            if self.pending.len().saturating_add(content.len()) > MAX_FRAME_BYTES {
                self.pending.clear();
                self.failed = true;
                return Err(ProtocolError::OversizedFrame);
            }
            self.pending.extend_from_slice(content);
            if terminated {
                if self.pending.last() == Some(&b'\r') {
                    self.pending.pop();
                }
                if !self.pending.is_empty() {
                    frames.push(std::mem::take(&mut self.pending));
                }
            }
        }
        Ok(frames)
    }

    /// Read-only custody accounting for a retained native parser. An empty
    /// buffer does not prove protocol completion or authorize output release.
    pub fn pending_bytes(&self) -> usize {
        self.pending.len()
    }
    pub fn retained_bytes(&self) -> usize {
        self.pending.capacity()
    }

    /// EOF halfway through a frame is a transport failure, not a complete event.
    pub fn finish(self) -> Result<(), ProtocolError> {
        if self.failed || !self.pending.is_empty() {
            Err(ProtocolError::InvalidFrame)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_chunked_utf8_and_multiple_crlf_frames() {
        let input = "{\"text\":\"🙂\"}\r\n\n{\"ok\":true}\n".as_bytes();
        let mut decoder = JsonLineDecoder::default();
        let frames: Vec<_> = input
            .chunks(3)
            .flat_map(|chunk| decoder.push(chunk).unwrap())
            .collect();
        assert_eq!(frames.len(), 2);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&frames[0]).unwrap()["text"],
            "🙂"
        );
        decoder.finish().unwrap();
    }

    #[test]
    fn unterminated_lines_are_bounded_and_transport_failures_are_sticky() {
        let mut decoder = JsonLineDecoder::default();
        assert!(decoder
            .push(&vec![b'x'; MAX_FRAME_BYTES])
            .unwrap()
            .is_empty());
        assert_eq!(decoder.push(b"x"), Err(ProtocolError::OversizedFrame));
        assert_eq!(decoder.push(b"{}\n"), Err(ProtocolError::InvalidFrame));
        let mut truncated = JsonLineDecoder::default();
        truncated.push(b"{\"partial\":").unwrap();
        assert_eq!(truncated.finish(), Err(ProtocolError::InvalidFrame));
    }
}
