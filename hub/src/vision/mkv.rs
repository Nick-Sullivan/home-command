//! Cuts ffmpeg's piped Matroska into pieces that can be kept, dropped and
//! written back as a file: the header, then clusters (one
//! frame each, see `record_args`) that carry their own absolute time. The header followed by
//! any run of clusters that starts on a keyframe is a playable clip.
//!
//! Only what ffmpeg writes to a pipe is understood: a segment of unknown
//! size holding elements of known size.

use anyhow::{Result, bail};

const SEGMENT: u64 = 0x1853_8067;
const CLUSTER: u64 = 0x1F43_B675;
const TIMESTAMP: u64 = 0xE7;
const SIMPLE_BLOCK: u64 = 0xA3;

/// Far more than a frame of substream; past it the stream is garbage.
const MAX_ELEMENT: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Cluster {
    /// Its first frame's arrival, Unix seconds.
    pub start: f64,
    /// Whether it starts with a keyframe, so a clip can start here.
    pub keyframe: bool,
    pub bytes: Vec<u8>,
}

#[derive(Default)]
pub struct Splitter {
    buf: Vec<u8>,
    header: Vec<u8>,
}

impl Splitter {
    /// Everything before the first cluster; complete once one has come out.
    pub fn header(&self) -> &[u8] {
        &self.header
    }

    /// Takes the next bytes of the stream; returns the clusters they finish.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Cluster>> {
        self.buf.extend_from_slice(bytes);
        let mut clusters = Vec::new();
        let mut at = 0;
        while let Some(e) = element(&self.buf[at..])? {
            let end = if e.id == SEGMENT {
                // Step into it: its children follow.
                at + e.body
            } else {
                let Some(size) = e.size.filter(|&s| s <= MAX_ELEMENT) else {
                    bail!("element {:#x} has no usable size", e.id);
                };
                at + e.body + size as usize
            };
            if end > self.buf.len() {
                break;
            }
            let whole = &self.buf[at..end];
            if e.id == CLUSTER {
                clusters.push(cluster(whole, e.body)?);
            } else if clusters.is_empty() {
                self.header.extend_from_slice(whole);
            }
            at = end;
        }
        self.buf.drain(..at);
        Ok(clusters)
    }
}

struct Element {
    id: u64,
    /// `None`: unknown (it runs to the end of the stream).
    size: Option<u64>,
    /// Where its contents start.
    body: usize,
}

/// The element at the start of `b`; `None` until its id and size are there.
fn element(b: &[u8]) -> Result<Option<Element>> {
    let Some((id, id_len)) = vint(b)? else {
        return Ok(None);
    };
    let Some((size, size_len)) = vint(&b[id_len..])? else {
        return Ok(None);
    };
    let value_bits = (1u64 << (7 * size_len)) - 1;
    let size = size & value_bits;
    Ok(Some(Element {
        id,
        size: (size != value_bits).then_some(size),
        body: id_len + size_len,
    }))
}

/// A variable-length number with its length marker still in it, and its
/// length.
fn vint(b: &[u8]) -> Result<Option<(u64, usize)>> {
    let Some(&first) = b.first() else {
        return Ok(None);
    };
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        bail!("not Matroska");
    }
    Ok(b.get(..len).map(|b| (big_endian(b), len)))
}

fn big_endian(b: &[u8]) -> u64 {
    b.iter().fold(0, |v, &x| v << 8 | u64::from(x))
}

fn cluster(whole: &[u8], body: usize) -> Result<Cluster> {
    let mut rest = &whole[body..];
    let mut start = None;
    while let Some(e) = element(rest)? {
        let end = e.body.saturating_add(e.size.unwrap_or(u64::MAX) as usize);
        let Some(content) = rest.get(e.body..end) else {
            bail!("a cluster's element runs past its end");
        };
        match e.id {
            TIMESTAMP if content.len() <= 8 => {
                start = Some(big_endian(content) as f64 / 1000.0); // milliseconds
            }
            // Track (one byte for the only track), time (two), flags.
            SIMPLE_BLOCK => {
                let Some(start) = start else {
                    bail!("a cluster without a timestamp");
                };
                return Ok(Cluster {
                    start,
                    keyframe: content.get(3).is_some_and(|flags| flags & 0x80 != 0),
                    bytes: whole.to_vec(),
                });
            }
            _ => {}
        }
        rest = &rest[end..];
    }
    // Only the stream's very last frame comes in another kind of block.
    Ok(Cluster {
        start: start.unwrap_or(0.0),
        keyframe: false,
        bytes: whole.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few seconds of ffmpeg's test pattern, piped out of ffmpeg 9.1 with the
    /// recorder's own output options.
    const STREAM: &[u8] = include_bytes!("../../tests/fixtures/vision/testsrc.mkv");

    #[test]
    fn the_pieces_add_up_to_the_stream_however_it_arrives() {
        for chunk in [1, 7, 1000, STREAM.len()] {
            let mut splitter = Splitter::default();
            let mut clusters = Vec::new();
            for bytes in STREAM.chunks(chunk) {
                clusters.extend(splitter.push(bytes).unwrap());
            }
            let mut joined = splitter.header().to_vec();
            for c in &clusters {
                joined.extend(&c.bytes);
            }
            assert!(STREAM.starts_with(&joined), "chunks of {chunk}");
            // ffmpeg may end the file with an index, which isn't kept.
            assert!(STREAM.len() - joined.len() < 200, "chunks of {chunk}");
        }
    }

    #[test]
    fn clusters_carry_their_arrival_time_and_whether_they_start_on_a_keyframe() {
        let clusters = Splitter::default().push(STREAM).unwrap();
        assert_eq!(clusters[0].start, 1798002378.820);
        assert!(clusters[0].keyframe);
        assert!(clusters.windows(2).all(|w| w[0].start < w[1].start));
        // A keyframe every 2 s.
        assert!(clusters.iter().filter(|c| c.keyframe).count() >= 3);
        assert!(clusters.len() > 50, "one frame each");
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(Splitter::default().push(&[0; 16]).is_err());
    }
}
