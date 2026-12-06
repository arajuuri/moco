//! AWS event-stream framing, the binary format Bedrock streams responses in (not SSE).
//!
//! A message is `total_len u32 | headers_len u32 | prelude_crc u32 | headers | payload | message_crc u32` (all big
//! endian). `prelude_crc` covers the first 8 bytes and `message_crc` everything before it; both are CRC-32 (IEEE, as in
//! zlib). A header is `name_len u8 | name | type u8 | value`. Only string headers (type 7) matter to moco
//! (`:message-type`, `:event-type`, `:exception-type`); the others are skipped by size.
use super::ProviderError;
use super::TransportKind;

/// Messages larger than this are treated as corruption (AWS caps event payloads far below it).
const MAX_MESSAGE: usize = 16 * 1024 * 1024;
const PRELUDE: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// The string-valued headers, in order.
    pub headers: Vec<(String, String)>,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// CRC-32 (IEEE 802.3, reflected, polynomial 0xEDB88320), bitwise: frames are small and few.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn corrupt(what: impl std::fmt::Display) -> ProviderError {
    ProviderError::Transport { kind: TransportKind::Other, message: format!("corrupt event stream: {what}") }
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Incremental decoder: `push` what arrived, then take frames with `next_frame` until it returns `None`.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next complete frame, `None` if more bytes are needed. A bad CRC or impossible length is an error (and the
    /// decoder is then useless: the stream cannot be resynchronized).
    pub fn next_frame(&mut self) -> Result<Option<Frame>, ProviderError> {
        if self.buf.len() < PRELUDE {
            return Ok(None);
        }
        if crc32(&self.buf[..8]) != be32(&self.buf[8..12]) {
            return Err(corrupt("prelude checksum mismatch"));
        }
        let (total, headers_len) = (be32(&self.buf[0..4]) as usize, be32(&self.buf[4..8]) as usize);
        if !(PRELUDE + 4..=MAX_MESSAGE).contains(&total) || headers_len > total - PRELUDE - 4 {
            return Err(corrupt(format!("impossible lengths (total {total}, headers {headers_len})")));
        }
        if self.buf.len() < total {
            return Ok(None);
        }
        if crc32(&self.buf[..total - 4]) != be32(&self.buf[total - 4..total]) {
            return Err(corrupt("message checksum mismatch"));
        }
        let headers = parse_headers(&self.buf[PRELUDE..PRELUDE + headers_len])?;
        let payload = self.buf[PRELUDE + headers_len..total - 4].to_vec();
        self.buf.drain(..total);
        Ok(Some(Frame { headers, payload }))
    }

    /// Call at the end of the body: bytes of a half-received message mean the connection dropped.
    pub fn finish(&self) -> Result<(), ProviderError> {
        if self.buf.is_empty() {
            Ok(())
        } else {
            Err(ProviderError::Transport { kind: TransportKind::Other, message: format!("stream ended in the middle of a message ({} bytes pending)", self.buf.len()) })
        }
    }
}

fn parse_headers(mut h: &[u8]) -> Result<Vec<(String, String)>, ProviderError> {
    let mut out = vec![];
    let short = || corrupt("truncated header");
    while !h.is_empty() {
        let name_len = h[0] as usize;
        if h.len() < 1 + name_len + 1 {
            return Err(short());
        }
        let name = String::from_utf8_lossy(&h[1..1 + name_len]).into_owned();
        let kind = h[1 + name_len];
        h = &h[2 + name_len..];
        let take = |h: &[u8], n: usize| if h.len() >= n { Ok(n) } else { Err(short()) };
        let size = match kind {
            0 | 1 => 0,
            2 => take(h, 1)?,
            3 => take(h, 2)?,
            4 => take(h, 4)?,
            5 | 8 => take(h, 8)?,
            9 => take(h, 16)?,
            6 | 7 => {
                take(h, 2)?;
                2 + take(&h[2..], u16::from_be_bytes([h[0], h[1]]) as usize)?
            }
            other => return Err(corrupt(format!("unknown header type {other}"))),
        };
        if kind == 7 {
            out.push((name, String::from_utf8_lossy(&h[2..size]).into_owned()));
        }
        h = &h[size..];
    }
    Ok(out)
}

/// Build a frame; for tests (and the fake Bedrock server).
#[cfg(test)]
pub fn encode(headers: &[(&str, &str)], payload: &[u8]) -> Vec<u8> {
    let mut hb = vec![];
    for (k, v) in headers {
        hb.push(k.len() as u8);
        hb.extend_from_slice(k.as_bytes());
        hb.push(7);
        hb.extend_from_slice(&(v.len() as u16).to_be_bytes());
        hb.extend_from_slice(v.as_bytes());
    }
    let total = PRELUDE + hb.len() + payload.len() + 4;
    let mut m = Vec::with_capacity(total);
    m.extend_from_slice(&(total as u32).to_be_bytes());
    m.extend_from_slice(&(hb.len() as u32).to_be_bytes());
    m.extend_from_slice(&crc32(&m[..8]).to_be_bytes());
    m.extend_from_slice(&hb);
    m.extend_from_slice(payload);
    m.extend_from_slice(&crc32(&m).to_be_bytes());
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    /// A message AWS documents in the event-stream spec's examples would be ideal; this one is built by `encode`, and
    /// `crc32` is checked against the standard value above, so the two together pin the format.
    #[test]
    fn decodes_frames_fed_in_arbitrary_pieces() {
        let a = encode(&[(":event-type", "contentBlockDelta"), (":message-type", "event")], br#"{"x":1}"#);
        let b = encode(&[], b"");
        let all: Vec<u8> = a.iter().chain(&b).copied().collect();
        for step in [1, 3, 7, all.len()] {
            let mut d = Decoder::default();
            let mut frames = vec![];
            for piece in all.chunks(step) {
                d.push(piece);
                while let Some(f) = d.next_frame().unwrap() {
                    frames.push(f);
                }
            }
            assert_eq!(frames.len(), 2, "step {step}");
            assert_eq!(frames[0].header(":event-type"), Some("contentBlockDelta"));
            assert_eq!(frames[0].header(":message-type"), Some("event"));
            assert_eq!(frames[0].payload, br#"{"x":1}"#);
            assert_eq!((frames[1].headers.len(), frames[1].payload.len()), (0, 0));
            d.finish().unwrap();
        }
    }

    #[test]
    fn corruption_and_truncation_are_errors() {
        let good = encode(&[(":event-type", "e")], b"payload");
        // A flipped bit in the prelude, the headers, the payload and the trailing checksum.
        for at in [1, 9, PRELUDE + 3, good.len() - 6, good.len() - 1] {
            let mut bad = good.clone();
            bad[at] ^= 0x01;
            let mut d = Decoder::default();
            d.push(&bad);
            assert!(matches!(d.next_frame(), Err(ProviderError::Transport { .. })), "flip at {at}");
        }
        // An absurd length with a valid prelude checksum.
        let mut huge = vec![];
        huge.extend_from_slice(&u32::MAX.to_be_bytes());
        huge.extend_from_slice(&0u32.to_be_bytes());
        huge.extend_from_slice(&crc32(&huge).to_be_bytes());
        let mut d = Decoder::default();
        d.push(&huge);
        assert!(d.next_frame().is_err());
        // A message cut off at the end of the body is not silently dropped.
        let mut d = Decoder::default();
        d.push(&good[..good.len() - 3]);
        assert_eq!(d.next_frame().unwrap(), None);
        assert!(matches!(d.finish(), Err(ProviderError::Transport { .. })));
        // Fewer than 12 bytes: wait for more.
        let mut d = Decoder::default();
        d.push(&good[..5]);
        assert_eq!(d.next_frame().unwrap(), None);
    }

    #[test]
    fn non_string_headers_are_skipped() {
        // header "a" = int 5 (type 4), then "b" = string "ok".
        let mut hb = vec![1, b'a', 4, 0, 0, 0, 5];
        hb.extend_from_slice(&[1, b'b', 7, 0, 2, b'o', b'k']);
        assert_eq!(parse_headers(&hb).unwrap(), vec![("b".to_string(), "ok".to_string())]);
        assert!(parse_headers(&[1, b'a', 7, 0, 9, b'x']).is_err(), "a string longer than the header block");
        assert!(parse_headers(&[1, b'a', 42]).is_err(), "unknown type");
    }
}
