//! The event stream: `eventManager.cgi?action=attach&codes=[All]&heartbeat=N`.
//!
//! The response is `multipart/x-mixed-replace` that never ends. Each part is
//! either `Heartbeat` or one or more lines like
//! `Code=VideoMotion;action=Start;index=0` optionally followed by
//! `;data={...}` (JSON that may span lines).
//!
//! [`StreamParser`] is fed raw network chunks, which can split anywhere,
//! including inside the boundary, and yields complete part bodies.

/// Query string for attaching. `heartbeat` is in seconds.
pub fn attach_path(heartbeat_secs: u64) -> String {
    format!("/cgi-bin/eventManager.cgi?action=attach&codes=[All]&heartbeat={heartbeat_secs}")
}

/// The boundary from a `Content-Type: multipart/...; boundary=xyz` header.
pub fn boundary_from_content_type(content_type: &str) -> Option<String> {
    content_type.split(';').find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        k.eq_ignore_ascii_case("boundary")
            .then(|| v.trim().trim_matches('"').to_string())
    })
}

pub struct StreamParser {
    /// `--` plus the boundary, as it appears in the body.
    delimiter: Vec<u8>,
    buf: Vec<u8>,
}

impl StreamParser {
    pub fn new(boundary: &str) -> Self {
        let boundary = boundary.trim_start_matches("--");
        Self {
            delimiter: format!("--{boundary}").into_bytes(),
            buf: Vec::new(),
        }
    }

    /// Feeds one chunk and returns any part bodies it completed.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut parts = Vec::new();
        while let Some(part) = self.next_part() {
            parts.push(part);
        }
        parts
    }

    fn next_part(&mut self) -> Option<String> {
        let start = find(&self.buf, &self.delimiter, 0)?;
        // Anything before the first delimiter is preamble; drop it.
        if start > 0 {
            self.buf.drain(..start);
        }
        let after_delim = self.delimiter.len();
        let headers_start = after_delim + line_end_len(&self.buf[after_delim..])?;
        let (headers_end, sep_len) = find_header_end(&self.buf, headers_start)?;
        let headers = String::from_utf8_lossy(&self.buf[headers_start..headers_end]);
        let body_start = headers_end + sep_len;

        let next_delim = find(&self.buf, &self.delimiter, body_start);
        let body_end = match (content_length(&headers), next_delim) {
            // A delimiter before the declared end means Content-Length was
            // wrong; trust the delimiter.
            (Some(len), Some(d)) if d < body_start + len => d,
            // Content-Length lets us emit as soon as the body arrives, rather
            // than waiting for the next delimiter (up to a heartbeat later).
            (Some(len), _) if self.buf.len() >= body_start + len => body_start + len,
            (Some(_), _) => return None,
            (None, d) => d?,
        };
        let body = String::from_utf8_lossy(&self.buf[body_start..body_end])
            .trim()
            .to_string();
        self.buf.drain(..body_end);
        Some(body)
    }
}

/// Length of the line ending at the start of `bytes` (after a delimiter), or
/// `None` if more data is needed to know.
fn line_end_len(bytes: &[u8]) -> Option<usize> {
    match bytes {
        [b'\r', b'\n', ..] => Some(2),
        [b'\n', ..] => Some(1),
        [b'\r'] | [] => None,
        // Not a line ending: treat the headers as starting right here.
        _ => Some(0),
    }
}

fn find_header_end(buf: &[u8], from: usize) -> Option<(usize, usize)> {
    let crlf = find(buf, b"\r\n\r\n", from).map(|i| (i, 4));
    let lf = find(buf, b"\n\n", from).map(|i| (i, 2));
    match (crlf, lf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

fn content_length(headers: &str) -> Option<usize> {
    headers.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| v.trim().parse().ok())?
    })
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|i| i + from)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DahuaEvent {
    Heartbeat,
    Event {
        code: String,
        action: String,
        index: u32,
        data: Option<String>,
    },
}

/// Turns one part body into events. Unrecognised lines are skipped.
pub fn parse_part(body: &str) -> Vec<DahuaEvent> {
    if body.trim() == "Heartbeat" {
        return vec![DahuaEvent::Heartbeat];
    }
    // Split into records at each line starting with `Code=`; `data` JSON may
    // run over several lines and belongs to the record above it.
    let mut records: Vec<String> = Vec::new();
    for line in body.lines() {
        if line.trim_start().starts_with("Code=") {
            records.push(line.trim().to_string());
        } else if let Some(last) = records.last_mut() {
            last.push('\n');
            last.push_str(line);
        }
    }
    records.iter().filter_map(|r| parse_record(r)).collect()
}

fn parse_record(record: &str) -> Option<DahuaEvent> {
    let (head, data) = match record.split_once(";data=") {
        Some((h, d)) => (h, Some(d.trim().to_string())),
        None => (record, None),
    };
    let mut code = None;
    let mut action = None;
    let mut index = 0;
    for field in head.split(';') {
        match field.split_once('=') {
            Some(("Code", v)) => code = Some(v.to_string()),
            Some(("action", v)) => action = Some(v.to_string()),
            Some(("index", v)) => index = v.trim().parse().unwrap_or(0),
            _ => {}
        }
    }
    Some(DahuaEvent::Event {
        code: code?,
        action: action.unwrap_or_default(),
        index,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundary_comes_from_content_type() {
        assert_eq!(
            boundary_from_content_type("multipart/x-mixed-replace; boundary=myboundary").as_deref(),
            Some("myboundary")
        );
        assert_eq!(boundary_from_content_type("text/plain"), None);
    }

    #[test]
    fn record_with_data_keeps_semicolons_in_json() {
        let events = parse_part("Code=VideoMotion;action=Start;index=0;data={\n \"a\": \"x;y\"\n}");
        assert_eq!(
            events,
            vec![DahuaEvent::Event {
                code: "VideoMotion".into(),
                action: "Start".into(),
                index: 0,
                data: Some("{\n \"a\": \"x;y\"\n}".into()),
            }]
        );
    }

    #[test]
    fn junk_lines_are_ignored() {
        assert_eq!(parse_part("hello\nworld"), vec![]);
    }
}
