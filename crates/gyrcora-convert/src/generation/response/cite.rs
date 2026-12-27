//! Where citations belong, and how to show a source without a field for it.
//!
//! In the IR a position counts the characters of one part. Protocols count bytes or
//! characters, from the start of a part or of the whole answer.
use super::{
    Report,
    items::{byte_range, character_range, characters},
};
use gyrcora_ir::generation::{Citation, CitationSource, Span, Unit};

/// One visible text of an answer, and its place among all native parts.
pub(crate) struct Passage<'a> {
    pub place: usize,
    pub text: &'a str,
}

/// A native position in UTF-8 bytes.
pub(crate) struct Segment<'a> {
    pub start: usize,
    pub end: usize,
    /// The native part. Without one the position counts from the start of the answer.
    pub place: Option<usize>,
    /// A copy of the supported text.
    pub quoted: Option<&'a str>,
}

/// The passages a segment covers, with the characters it covers in each of them. The
/// copy of the text decides, because models count parts and offsets differently when
/// thoughts come first. Nothing is returned when the position fits nowhere.
pub(crate) fn locate(passages: &[Passage<'_>], segment: &Segment<'_>) -> Vec<(usize, Span)> {
    if segment.start >= segment.end {
        return Vec::new();
    }
    let fits = |passage: &Passage<'_>| {
        let slice = passage.text.get(segment.start..segment.end);
        slice.is_some_and(|slice| segment.quoted.is_none_or(|quoted| quoted == slice))
    };
    if let Some(place) = segment.place {
        let named = passages.iter().position(|passage| passage.place == place);
        let at = named.filter(|at| fits(&passages[*at])).or_else(|| {
            passages
                .iter()
                .position(fits)
                .filter(|_| segment.quoted.is_some())
        });
        if let Some(at) = at {
            return vec![(at, span(passages[at].text, segment.start, segment.end))];
        }
        // Protobuf JSON leaves out a part index of zero.
        if named.is_none() && place > 0 && segment.quoted.is_none() {
            return Vec::new();
        }
    }
    across(passages, segment)
        .or_else(|| Some(vec![only(passages, segment.quoted?)?]))
        .unwrap_or_default()
}

/// Read the position as one in the whole answer.
fn across(passages: &[Passage<'_>], segment: &Segment<'_>) -> Option<Vec<(usize, Span)>> {
    let lengths = passages.iter().map(|passage| passage.text.len() as u64);
    let mut rest = segment.quoted;
    let mut out = Vec::new();
    for (at, start, end) in spread(lengths, segment.start as u64, segment.end as u64)? {
        let text = passages[at].text;
        let (start, end) = (start as usize, end as usize);
        let slice = text.get(start..end)?;
        rest = match rest {
            Some(rest) => Some(rest.strip_prefix(slice)?),
            None => None,
        };
        out.push((at, span(text, start, end)));
    }
    rest.is_none_or(str::is_empty).then_some(out)
}

/// A text that occurs once needs no position.
fn only(passages: &[Passage<'_>], quoted: &str) -> Option<(usize, Span)> {
    if quoted.is_empty() {
        return None;
    }
    let mut found = passages.iter().enumerate().flat_map(|(at, passage)| {
        let matches = passage.text.match_indices(quoted);
        matches.map(move |(start, _)| (at, start))
    });
    let (at, start) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    Some((at, span(passages[at].text, start, start + quoted.len())))
}

fn span(text: &str, start: usize, end: usize) -> Span {
    let before = characters(&text[..start]);
    Span {
        start: before,
        end: before + characters(&text[start..end]),
        unit: Unit::Character,
    }
}

/// Split a range of the whole answer at the borders of its passages. Return nothing when
/// it ends behind them.
pub(crate) fn spread(
    lengths: impl Iterator<Item = u64>,
    start: u64,
    end: u64,
) -> Option<Vec<(usize, u64, u64)>> {
    let mut out = Vec::new();
    let mut before = 0;
    for (at, length) in lengths.enumerate() {
        let from = start.saturating_sub(before);
        let to = end.saturating_sub(before).min(length);
        if from < to {
            out.push((at, from, to));
        }
        before += length;
        if before >= end {
            return (!out.is_empty()).then_some(out);
        }
    }
    None
}

/// The cited characters of a text, for clients that require a position. A source without
/// one is placed at the end, which claims no particular text.
pub(crate) fn position(citation: &Citation, text: &str, report: &mut Report) -> (u64, u64) {
    let range = citation.target.as_ref();
    let range = range.and_then(|target| character_range(target, text));
    within(range, characters(text), report)
}

pub(crate) fn within(range: Option<(u64, u64)>, length: u64, report: &mut Report) -> (u64, u64) {
    match range.filter(|(start, end)| start <= end && *end <= length) {
        Some(range) => range,
        None => {
            report.loss(
                "citations.position",
                "a source without a position is placed at the end of the text",
            );
            (length, length)
        }
    }
}

/// The cited bytes of a text. A single point stays one.
pub(crate) fn bytes(citation: &Citation, text: &str) -> Option<(usize, usize)> {
    let range = byte_range(citation.target.as_ref()?, text)?;
    text.get(range.0..range.1).map(|_| range)
}

/// Only the issuer accepts its credential, and it is never shown to other clients.
pub(crate) fn unsealed(citation: &Citation, report: &mut Report) {
    if citation.replay.is_some() {
        report.loss(
            "citations.credential",
            "the credential belongs to another protocol",
        );
    }
}

/// Clients without a field for the cited content only get the source.
pub(crate) fn unquoted(citation: &Citation, report: &mut Report) {
    unsealed(citation, report);
    if citation.quoted_text.is_some() {
        report.loss(
            "citations.quoted_text",
            "the client only sees where the cited content comes from",
        );
    }
}

pub(crate) const SOURCES: &str = "Sources:";
pub(crate) const RESULTS: &str = "Search results:";

/// Sources for clients that can only show them as text. The text is a part of its own,
/// so that the answer stays as the model wrote it.
#[derive(Default)]
pub(crate) struct Listing {
    lines: Vec<String>,
}

impl Listing {
    pub fn cite(&mut self, citation: &Citation) {
        let (title, address) = match &citation.source {
            CitationSource::Url { url, title } => (title.as_deref(), Some(url.clone())),
            CitationSource::File {
                id, filename, page, ..
            } => {
                let page = page.map(|page| format!(", page {page}"));
                let address = format!("{id}{}", page.unwrap_or_default());
                (filename.as_deref(), Some(address))
            }
            CitationSource::Document {
                index,
                title,
                file_id,
                span,
            } => {
                let place = match span.unit {
                    Unit::Page => format!(", page {}", span.start),
                    _ => String::new(),
                };
                let name = file_id.clone();
                let name = name.unwrap_or_else(|| format!("document {}", index + 1));
                (title.as_deref(), Some(name + &place))
            }
            CitationSource::SearchResult { source, title, .. } => {
                (title.as_deref(), Some(source.clone()))
            }
        };
        self.add(title, address.as_deref(), citation.quoted_text.as_deref());
    }

    pub fn add(&mut self, title: Option<&str>, address: Option<&str>, quoted: Option<&str>) {
        let title = title.map(one_line).filter(|title| !title.is_empty());
        let address = address.map(one_line).filter(|address| !address.is_empty());
        let mut line = match (title, address) {
            (Some(title), Some(address)) if title != address => format!("- {title}: {address}"),
            (Some(name), _) | (None, Some(name)) => format!("- {name}"),
            (None, None) => return,
        };
        if let Some(quoted) = quoted.filter(|quoted| !quoted.trim().is_empty()) {
            for quoted in quoted.trim().lines() {
                line.push_str("\n  > ");
                line.push_str(quoted);
            }
        }
        if !self.lines.contains(&line) {
            self.lines.push(line);
        }
    }

    /// Whether a text of the history is such a list, and not of the model.
    pub fn wrote(text: &str) -> bool {
        let text = text.strip_prefix("\n\n");
        text.is_some_and(|text| {
            let mut headings = [SOURCES, RESULTS].into_iter();
            headings.any(|heading| {
                let rest = text.strip_prefix(heading);
                rest.is_some_and(|rest| rest.starts_with("\n- "))
            })
        })
    }

    /// The text to show, and an empty list to continue with.
    pub fn take(&mut self, heading: &str) -> Option<String> {
        if self.lines.is_empty() {
            return None;
        }
        let lines = std::mem::take(&mut self.lines);
        Some(format!("\n\n{heading}\n{}", lines.join("\n")))
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
