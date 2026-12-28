//! A bounded observer of data fields. It never owns the transport stream.
use crate::{Meter, Part};

pub struct Sse {
    limit: usize,
    line: Vec<u8>,
    data: Vec<u8>,
    cr: bool,
    first: bool,
    skipping: bool,
    nonempty: bool,
}

impl Sse {
    pub fn new(max_event_bytes: usize) -> Self {
        Self {
            limit: max_event_bytes,
            line: Vec::new(),
            data: Vec::new(),
            cr: false,
            first: true,
            skipping: false,
            nonempty: false,
        }
    }

    /// Process any split, including a CRLF or a UTF-8 code point split across chunks.
    pub fn push(&mut self, meter: &mut Meter, bytes: &[u8]) {
        for &b in bytes {
            let cr = self.cr;
            self.cr = b == b'\r';
            if cr && b == b'\n' {
                continue;
            }
            if matches!(b, b'\r' | b'\n') {
                self.end_line(meter);
                self.nonempty = false;
                self.first = false;
            } else {
                self.nonempty = true;
                if self.skipping {
                    continue;
                }
                if self.line.len() + self.data.len() >= self.limit {
                    self.skipping = true;
                    meter.incomplete();
                } else {
                    self.line.push(b);
                }
            }
        }
    }

    fn end_line(&mut self, meter: &mut Meter) {
        if !self.nonempty {
            let data = self.data.trim_ascii();
            if !self.skipping && !data.is_empty() && data != b"[DONE]" {
                meter.bytes(Part::Event, data);
            }
            self.data.clear();
            self.skipping = false;
        } else if !self.skipping {
            let mut line = self.line.as_slice();
            if self.first {
                line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
            }
            if let Some(data) = line.strip_prefix(b"data:") {
                self.data
                    .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
                self.data.push(b'\n');
            } else if line == b"data" {
                self.data.push(b'\n');
            }
        }
        self.line.clear();
    }

    pub fn finish(self, meter: &mut Meter) {
        if !self.data.is_empty() || self.nonempty {
            meter.incomplete();
        }
    }
}
