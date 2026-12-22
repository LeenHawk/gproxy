use super::{FileRef, Sealed};
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Citation {
    pub source: CitationSource,
    pub title: Option<String>,
    pub quote: Option<String>,
    pub span: Option<Range<u64>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CitationSource {
    Web {
        url: String,
        sealed: Option<Sealed>,
    },
    Document {
        index: u64,
        file: Option<FileRef>,
        location: Option<Location>,
    },
    SearchResult {
        index: u64,
        source: String,
        location: Option<Location>,
    },
    File {
        file: FileRef,
        container: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    Characters(Range<u64>),
    Pages(Range<u64>),
    Blocks(Range<u64>),
}
