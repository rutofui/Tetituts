//! Bounded fragmentation for an ordered BLE GATT byte-message path.
//!
//! This codec treats bytes as opaque authenticated transport data. It does not
//! provide Bluetooth adapters or an application security handshake.

use std::io;

const HEADER_LEN: usize = 8;
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Split one message into wire fragments. `payload_limit` is the maximum
/// fragment size excluding the codec header.
pub fn fragment(message: &[u8], payload_limit: usize) -> io::Result<Fragmenter<'_>> {
    if payload_limit == 0 || payload_limit > u16::MAX as usize {
        return Err(invalid("invalid negotiated BLE payload size"));
    }
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(invalid("BLE message exceeds limit"));
    }
    Ok(Fragmenter {
        message,
        payload_limit,
        next_sequence: 0,
        empty_pending: message.is_empty(),
    })
}

/// Lazy wire-fragment iterator. It holds no per-message fragment collection.
pub struct Fragmenter<'a> {
    message: &'a [u8],
    payload_limit: usize,
    next_sequence: u32,
    empty_pending: bool,
}

impl Iterator for Fragmenter<'_> {
    type Item = Vec<u8>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.empty_pending {
            self.empty_pending = false;
            let mut frame = Vec::with_capacity(HEADER_LEN);
            frame.extend_from_slice(&0u32.to_be_bytes());
            frame.extend_from_slice(&0u32.to_be_bytes());
            return Some(frame);
        }
        let start = self.next_sequence as usize * self.payload_limit;
        // Sisa 0 (panjang kelipatan pas `payload_limit`): selesai, tanpa fragmen kosong.
        if start >= self.message.len() {
            return None;
        }
        let chunk = &self.message[start..self.message.len().min(start + self.payload_limit)];
        let mut frame = Vec::with_capacity(HEADER_LEN + chunk.len());
        frame.extend_from_slice(&self.next_sequence.to_be_bytes());
        frame.extend_from_slice(&(self.message.len() as u32).to_be_bytes());
        frame.extend_from_slice(chunk);
        self.next_sequence += 1;
        Some(frame)
    }
}

/// Reassembles one message at a time. Any malformed fragment clears the
/// in-progress message so the caller can start a fresh message at sequence 0.
pub struct Reassembler {
    payload_limit: usize,
    expected_sequence: u32,
    expected_total: Option<usize>,
    bytes: Vec<u8>,
}

impl Reassembler {
    pub fn new(payload_limit: usize) -> io::Result<Self> {
        if payload_limit == 0 || payload_limit > u16::MAX as usize {
            return Err(invalid("invalid negotiated BLE payload size"));
        }
        Ok(Self {
            payload_limit,
            expected_sequence: 0,
            expected_total: None,
            bytes: Vec::new(),
        })
    }

    pub fn reset(&mut self) {
        self.expected_sequence = 0;
        self.expected_total = None;
        self.bytes.clear();
    }

    /// Returns `Some(message)` only when the exact advertised length arrives.
    pub fn push(&mut self, frame: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let result = self.push_inner(frame);
        if result.is_err() {
            self.reset();
        }
        result
    }

    fn push_inner(&mut self, frame: &[u8]) -> io::Result<Option<Vec<u8>>> {
        if frame.len() < HEADER_LEN || frame.len() > HEADER_LEN + self.payload_limit {
            return Err(invalid("invalid BLE fragment length"));
        }
        let sequence = u32::from_be_bytes(frame[..4].try_into().unwrap());
        let total = u32::from_be_bytes(frame[4..8].try_into().unwrap()) as usize;
        let payload = &frame[HEADER_LEN..];
        if total > MAX_MESSAGE_BYTES {
            return Err(invalid("BLE message exceeds limit"));
        }
        if sequence != self.expected_sequence {
            return Err(invalid("out-of-order BLE fragment"));
        }
        if self.expected_sequence == 0 {
            self.expected_total = Some(total);
        } else if self.expected_total != Some(total) {
            return Err(invalid("BLE message length changed"));
        }
        let remaining = total.saturating_sub(self.bytes.len());
        let required = remaining.min(self.payload_limit);
        if payload.len() != required {
            return Err(invalid("incorrect BLE fragment payload length"));
        }
        self.bytes.extend_from_slice(payload);
        if self.bytes.len() == total {
            let message = std::mem::take(&mut self.bytes);
            self.expected_sequence = 0;
            self.expected_total = None;
            return Ok(Some(message));
        }
        self.expected_sequence = self
            .expected_sequence
            .checked_add(1)
            .ok_or_else(|| invalid("BLE sequence overflow"))?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_empty_single_and_multiple_fragments() {
        for message in [&b""[..], &b"abc"[..], &b"abcdefghij"[..]] {
            let frames = fragment(message, 4).unwrap().collect::<Vec<_>>();
            let mut decoder = Reassembler::new(4).unwrap();
            let mut decoded = None;
            for frame in frames {
                decoded = decoder.push(&frame).unwrap().or(decoded);
            }
            assert_eq!(decoded.as_deref(), Some(message));
        }
    }

    #[test]
    fn exact_multiple_of_payload_limit_has_no_trailing_empty_fragment() {
        for len in [4usize, 8, 12] {
            let message = vec![7u8; len];
            let frames = fragment(&message, 4).unwrap().collect::<Vec<_>>();
            assert_eq!(frames.len(), len / 4, "len {len}");
            assert!(frames.iter().all(|f| f.len() == HEADER_LEN + 4));
            let mut decoder = Reassembler::new(4).unwrap();
            let mut decoded = Vec::new();
            for frame in &frames {
                decoded.extend(decoder.push(frame).unwrap());
            }
            assert_eq!(decoded, [message]);
        }
        // Pesan kosong tetap tepat satu fragmen (hanya header).
        let empty = fragment(b"", 4).unwrap().collect::<Vec<_>>();
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].len(), HEADER_LEN);
        assert_eq!(
            Reassembler::new(4).unwrap().push(&empty[0]).unwrap(),
            Some(vec![])
        );
    }

    #[test]
    fn rejects_bounds_order_and_wrong_lengths_then_resets() {
        assert!(fragment(b"x", 0).is_err());
        let mut decoder = Reassembler::new(2).unwrap();
        let frames = fragment(b"abc", 2).unwrap().collect::<Vec<_>>();
        assert!(decoder.push(&frames[1]).is_err());
        let mut wrong = frames[0].clone();
        wrong.pop();
        assert!(decoder.push(&wrong).is_err());
        assert!(decoder.push(&frames[0]).unwrap().is_none());
        assert_eq!(decoder.push(&frames[1]).unwrap().unwrap(), b"abc");
        let mut oversized = Vec::from(0u32.to_be_bytes());
        oversized.extend_from_slice(&((MAX_MESSAGE_BYTES + 1) as u32).to_be_bytes());
        oversized.extend_from_slice(&[1, 2]);
        assert!(decoder.push(&oversized).is_err());
    }

    #[test]
    fn maximum_message_with_one_byte_payload_is_lazy() {
        let message = vec![0x5a; MAX_MESSAGE_BYTES];
        let mut frames = fragment(&message, 1).unwrap();
        let first = frames.next().unwrap();
        assert_eq!(first.len(), HEADER_LEN + 1);
        assert_eq!(u32::from_be_bytes(first[..4].try_into().unwrap()), 0);
        assert_eq!(
            u32::from_be_bytes(first[4..8].try_into().unwrap()),
            MAX_MESSAGE_BYTES as u32
        );
        assert_eq!(frames.next().unwrap().len(), HEADER_LEN + 1);
    }
}
