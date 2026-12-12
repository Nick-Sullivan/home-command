//! One MQTT message of a tunnel session: a kind, a sequence number and some
//! of the session's bytes.
//!
//! ```text
//! byte 0     kind: 0 = data, 1 = close
//! bytes 1-4  sequence number, big-endian; each side counts its own from 0
//! bytes 5-   data (empty for close)
//! ```
//!
//! IoT Core delivers QoS 1 messages at least once and doesn't promise their
//! order, so the receiver puts them back in order with [`Reorder`] and drops
//! duplicates. A close takes a sequence number too, so it's acted on after
//! the data sent before it.

use std::collections::BTreeMap;

use bytes::{BufMut, Bytes, BytesMut};

/// The most data in one frame. A TLS record is at most 16 KiB plus a little,
/// so a record usually fits in one or two frames; IoT Core allows 128 KB.
pub const MAX_DATA: usize = 16 * 1024;

const HEADER: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Data,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub seq: u32,
    pub kind: Kind,
    pub data: Bytes,
}

impl Frame {
    pub fn data(seq: u32, data: impl Into<Bytes>) -> Self {
        Self {
            seq,
            kind: Kind::Data,
            data: data.into(),
        }
    }

    pub fn close(seq: u32) -> Self {
        Self {
            seq,
            kind: Kind::Close,
            data: Bytes::new(),
        }
    }

    pub fn encode(&self) -> Bytes {
        let mut out = BytesMut::with_capacity(HEADER + self.data.len());
        out.put_u8(match self.kind {
            Kind::Data => 0,
            Kind::Close => 1,
        });
        out.put_u32(self.seq);
        out.put_slice(&self.data);
        out.freeze()
    }

    /// `None` for anything that isn't a frame: too short, an unknown kind,
    /// too much data, or a close with data.
    pub fn decode(bytes: &Bytes) -> Option<Self> {
        if bytes.len() < HEADER || bytes.len() > HEADER + MAX_DATA {
            return None;
        }
        let kind = match bytes[0] {
            0 => Kind::Data,
            1 if bytes.len() == HEADER => Kind::Close,
            _ => return None,
        };
        let seq = u32::from_be_bytes(bytes[1..HEADER].try_into().ok()?);
        Some(Self {
            seq,
            kind,
            data: bytes.slice(HEADER..),
        })
    }
}

/// Puts one direction of a session back in order.
#[derive(Debug, Default)]
pub struct Reorder {
    next: u32,
    early: BTreeMap<u32, Frame>,
}

/// More frames arrived ahead of a missing one than [`Reorder`] keeps: the
/// missing one is lost, so the session can't go on.
#[derive(Debug, PartialEq, Eq)]
pub struct TooFarAhead;

impl Reorder {
    /// How many frames may wait for a missing one.
    pub const LIMIT: usize = 64;

    /// Takes one frame and returns the frames now ready, in order. A
    /// duplicate returns nothing.
    pub fn push(&mut self, frame: Frame) -> Result<Vec<Frame>, TooFarAhead> {
        if frame.seq < self.next {
            return Ok(Vec::new());
        }
        if frame.seq > self.next {
            if !self.early.contains_key(&frame.seq) && self.early.len() >= Self::LIMIT {
                return Err(TooFarAhead);
            }
            self.early.insert(frame.seq, frame);
            return Ok(Vec::new());
        }
        let mut ready = vec![frame];
        self.next += 1;
        while let Some(f) = self.early.remove(&self.next) {
            ready.push(f);
            self.next += 1;
        }
        Ok(ready)
    }

    /// Whether frames are held back waiting for a missing one.
    pub fn waiting(&self) -> bool {
        !self.early.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for frame in [
            Frame::data(0, &b"hello"[..]),
            Frame::data(u32::MAX, Bytes::new()),
            Frame::close(7),
        ] {
            assert_eq!(Frame::decode(&frame.encode()), Some(frame));
        }
    }

    #[test]
    fn encodes_kind_then_big_endian_seq() {
        assert_eq!(
            &Frame::data(0x0102_0304, &b"x"[..]).encode()[..],
            &[0, 1, 2, 3, 4, b'x']
        );
        assert_eq!(&Frame::close(1).encode()[..], &[1, 0, 0, 0, 1]);
    }

    #[test]
    fn rejects_what_isnt_a_frame() {
        let bad: [&[u8]; 4] = [
            &[0, 0, 0],          // too short
            &[2, 0, 0, 0, 0],    // unknown kind
            &[1, 0, 0, 0, 0, 9], // close with data
            &[],
        ];
        for b in bad {
            assert_eq!(Frame::decode(&Bytes::copy_from_slice(b)), None, "{b:?}");
        }
        let mut big = vec![0u8; HEADER + MAX_DATA + 1];
        big[0] = 0;
        assert_eq!(Frame::decode(&Bytes::from(big)), None);
    }

    fn seqs(frames: Vec<Frame>) -> Vec<u32> {
        frames.into_iter().map(|f| f.seq).collect()
    }

    #[test]
    fn passes_frames_in_order_straight_through() {
        let mut r = Reorder::default();
        assert_eq!(seqs(r.push(Frame::data(0, Bytes::new())).unwrap()), [0]);
        assert_eq!(seqs(r.push(Frame::data(1, Bytes::new())).unwrap()), [1]);
        assert!(!r.waiting());
    }

    #[test]
    fn holds_early_frames_until_the_gap_fills() {
        let mut r = Reorder::default();
        assert!(r.push(Frame::data(2, Bytes::new())).unwrap().is_empty());
        assert!(r.push(Frame::close(3)).unwrap().is_empty());
        assert!(r.waiting());
        assert_eq!(seqs(r.push(Frame::data(0, Bytes::new())).unwrap()), [0]);
        assert_eq!(
            seqs(r.push(Frame::data(1, Bytes::new())).unwrap()),
            [1, 2, 3]
        );
        assert!(!r.waiting());
    }

    #[test]
    fn drops_duplicates() {
        let mut r = Reorder::default();
        r.push(Frame::data(0, &b"a"[..])).unwrap();
        assert!(r.push(Frame::data(0, &b"a"[..])).unwrap().is_empty());
        r.push(Frame::data(2, &b"c"[..])).unwrap();
        assert!(r.push(Frame::data(2, &b"c"[..])).unwrap().is_empty());
        let ready = r.push(Frame::data(1, &b"b"[..])).unwrap();
        let data: Vec<_> = ready.iter().map(|f| f.data.clone()).collect();
        assert_eq!(data, [&b"b"[..], &b"c"[..]]);
    }

    #[test]
    fn gives_up_when_too_much_waits() {
        let mut r = Reorder::default();
        for seq in 1..=Reorder::LIMIT as u32 {
            r.push(Frame::data(seq, Bytes::new())).unwrap();
        }
        // A duplicate of one already held is fine; a new one isn't.
        assert!(r.push(Frame::data(1, Bytes::new())).is_ok());
        assert_eq!(
            r.push(Frame::data(Reorder::LIMIT as u32 + 1, Bytes::new())),
            Err(TooFarAhead)
        );
    }
}
