/// Splits bytes at LF, CR and CRLF, wherever the reads were cut.
#[derive(Default)]
pub(super) struct Lines {
    line: Vec<u8>,
    cr: bool,
}

impl Lines {
    pub fn push(&mut self, bytes: &[u8], mut line: impl FnMut(&[u8])) {
        for &byte in bytes {
            let cr = std::mem::replace(&mut self.cr, byte == b'\r');
            match byte {
                b'\n' if cr => {}
                b'\r' | b'\n' => {
                    line(&self.line);
                    self.line.clear();
                }
                _ => self.line.push(byte),
            }
        }
    }
}

/// Joins the fields of server-sent events. Comments, IDs and retry hints are
/// not kept.
#[derive(Default)]
pub(super) struct Sse {
    name: Option<String>,
    data: Option<String>,
}

impl Sse {
    /// Returns the event that a blank line completes.
    pub fn line(&mut self, line: &[u8]) -> Option<(Option<String>, String)> {
        let line = String::from_utf8_lossy(line);
        let line = line.strip_prefix('\u{feff}').unwrap_or(&line);
        if line.is_empty() {
            let name = self.name.take();
            return Some((name, self.data.take()?));
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => self.name = Some(value.to_owned()),
            "data" => match &mut self.data {
                Some(data) => {
                    data.push('\n');
                    data.push_str(value);
                }
                None => self.data = Some(value.to_owned()),
            },
            _ => {}
        }
        None
    }
}
