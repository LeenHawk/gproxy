use super::{
    Carried, Credential, Opened, SEPARATOR, Safe, code_content, outgoing::total, part_content,
    shown,
};
use crate::{
    generation::{
        Report,
        request::{
            controls::text,
            history::{item, message},
        },
        response::cite::Listing,
    },
    state::Replay,
};
use gyrcora_ir::generation::{
    Content, Field, Input, Item, ItemBody, Part, Role, Sealed, Thought, ToolCall,
};
use gyrcora_protocol::Dialect;
use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
};

const FIELD: &str = "items.signature";

/// Gives sealed credentials in the history back to the content they were issued for.
/// Whatever does not fit its content any more is dropped and reported.
pub(crate) fn restore(
    input: &mut Input,
    client: Dialect,
    upstream: Dialect,
    replay: &Replay,
    report: &Report,
) {
    let (Some(vault), Field::Value(items)) = (replay.vault(), &mut input.items) else {
        return;
    };
    let reader = Reader {
        safe: Safe(vault.clone()),
        upstream,
        report,
        // Gemini clients keep the chunks of a stream as parts of their own.
        chunks: client == Dialect::Gemini,
        listed: client == Dialect::Claude,
    };
    let mut removed = vec![false; items.len()];
    let mut calls = Vec::new();
    let mut codes = Vec::new();
    let mut texts = Vec::new();
    let mut floor = 0;
    for index in 0..items.len() {
        let (before, rest) = items.split_at_mut(index);
        let Item { id, body, .. } = &mut rest[0];
        match body {
            ItemBody::Reasoning(thought) => {
                if thought.encrypted.is_none() && thought.redacted.is_none() {
                    continue;
                }
                for carried in reader.thought(thought) {
                    match carried {
                        Carried::Call {
                            id,
                            credential,
                            digest,
                        } => calls.push((id, credential, digest)),
                        Carried::Part {
                            start,
                            length,
                            credential,
                            digest,
                        } => texts.push(Slice {
                            carrier: index,
                            start,
                            length,
                            credential,
                            digest,
                        }),
                        Carried::Thought {
                            id: native,
                            encrypted,
                            redacted,
                            texts,
                            summary,
                            digest,
                        } => {
                            let seal = Seal {
                                encrypted,
                                redacted,
                                texts,
                                summary,
                                digest,
                            };
                            let joined = reader.join(before, floor, thought, &seal);
                            if reader.reasoning(thought, seal) {
                                *id = native;
                                removed[joined..index].fill(true);
                            }
                        }
                        Carried::Result { .. } => reader.changed(),
                        carried @ Carried::Code { .. } => codes.push(carried),
                    }
                }
                let readable = |texts: &[String]| texts.iter().any(|text| !text.is_empty());
                removed[index] = thought.encrypted.is_none()
                    && thought.redacted.is_none()
                    && !readable(&thought.text)
                    && !readable(&thought.summary);
                floor = index + 1;
            }
            ItemBody::ToolCall(call) => reader.call(call),
            ItemBody::ToolResult(result) => {
                let id = result.call_id.as_deref().unwrap_or_default();
                reader.result(id, &mut result.signature);
            }
            ItemBody::Message(message) => reader.parts(&mut message.content),
            _ => {}
        }
    }
    reader.calls(items, calls);
    for carried in codes {
        if !reader.code(items, carried) {
            reader.changed();
        }
    }
    reader.texts(items, texts, &mut removed);
    let mut removed = removed.into_iter();
    items.retain(|_| !removed.next().unwrap_or(false));
}

struct Reader<'a> {
    safe: Safe,
    upstream: Dialect,
    report: &'a Report,
    chunks: bool,
    /// Sources that the client could not show as citations are text in its history.
    listed: bool,
}

struct Seal {
    encrypted: Option<Credential>,
    redacted: Option<Credential>,
    texts: Vec<usize>,
    summary: bool,
    digest: String,
}

/// Signed text of an answer, and the item that brought its signature.
struct Slice {
    carrier: usize,
    start: usize,
    length: usize,
    credential: Credential,
    digest: String,
}

/// One text part within the texts of an answer.
struct Span {
    item: usize,
    part: usize,
    range: Range<usize>,
}

impl Reader<'_> {
    /// Leaves credentials alone that the gateway did not seal.
    fn open(&self, slot: &mut Option<Sealed>) -> Option<Carried> {
        match self.safe.open(slot.as_ref()?) {
            Opened::Foreign => {
                if matches!(slot, Some(sealed) if sealed.source.format == self.upstream.as_str()) {
                    self.report.unverified(
                        FIELD,
                        "forwarded without knowing which model or account issued it",
                    );
                }
                None
            }
            Opened::Refused => {
                *slot = None;
                self.report.loss(
                    FIELD,
                    "altered, or issued to another caller, account, model or operation",
                );
                None
            }
            Opened::Carried(carried) => {
                *slot = None;
                Some(carried)
            }
        }
    }

    fn changed(&self) {
        self.report
            .loss(FIELD, "the signed content is missing or was changed");
    }

    fn thought(&self, thought: &mut Thought) -> impl Iterator<Item = Carried> + use<> {
        let encrypted = self.open(&mut thought.encrypted);
        let redacted = self.open(&mut thought.redacted);
        encrypted.into_iter().chain(redacted)
    }

    /// Prepends unsigned reasoning right before the signature as far as it was signed.
    /// Returns the first item that was used.
    fn join(&self, before: &[Item], floor: usize, thought: &mut Thought, seal: &Seal) -> usize {
        let end = before.len();
        if !self.chunks {
            return end;
        }
        let wanted = total(&seal.texts, seal.summary);
        let mut length: usize = thought.text.iter().map(String::len).sum();
        let mut first = end;
        while length < wanted && first > floor {
            let ItemBody::Reasoning(earlier) = &before[first - 1].body else {
                break;
            };
            length += earlier.text.iter().map(String::len).sum::<usize>();
            first -= 1;
        }
        if first == end || length != wanted {
            return end;
        }
        let mut text = String::with_capacity(length);
        for item in &before[first..] {
            if let ItemBody::Reasoning(earlier) = &item.body {
                text.extend(earlier.text.iter().map(String::as_str));
            }
        }
        text.extend(thought.text.iter().map(String::as_str));
        if self.safe.digest(text.as_bytes()) != seal.digest {
            return end;
        }
        thought.text = vec![text];
        first
    }

    /// Return whether the credential and its text were restored.
    fn reasoning(&self, thought: &mut Thought, seal: Seal) -> bool {
        let raw = thought.text.iter().any(|text| !text.is_empty());
        let given = match raw {
            true => shown(&thought.text, false),
            false => shown(&thought.summary, true),
        };
        let matches = |text: &str| self.safe.digest(text.as_bytes()) == seal.digest;
        let text = if matches(&given) {
            Some(given)
        } else if raw && thought.text.len() > 1 {
            // Interactions lists the summaries, which Gemini parts hold as text.
            Some(shown(&thought.text, true)).filter(|text| matches(text))
        } else {
            None
        };
        // Claude signs the readable text. Other ciphertext does not depend on it.
        let claude = |credential: &Option<Credential>| matches!(credential, Some(c) if c.format == Dialect::Claude.as_str());
        let texts = match text {
            Some(text) => split(&text, &seal.texts, seal.summary),
            None if !raw && thought.summary.is_empty() && !claude(&seal.encrypted) => {
                Some(Vec::new())
            }
            None => None,
        };
        let Some(texts) = texts else {
            self.changed();
            return false;
        };
        let target = self.upstream;
        (thought.text, thought.summary) = match seal.summary {
            true => (Vec::new(), texts),
            false => (texts, Vec::new()),
        };
        thought.encrypted = seal.encrypted.map(|c| c.restore(target));
        thought.redacted = seal.redacted.map(|c| c.restore(target));
        true
    }

    fn call(&self, call: &mut ToolCall) {
        match self.open(&mut call.signature) {
            Some(Carried::Call {
                credential, digest, ..
            }) if self.safe.call(call) == digest => {
                call.signature = Some(credential.restore(self.upstream));
            }
            Some(_) => self.changed(),
            None => {}
        }
    }

    fn result(&self, call_id: &str, signature: &mut Option<Sealed>) {
        match self.open(signature) {
            Some(Carried::Result { credential, digest })
                if self.safe.digest(call_id.as_bytes()) == digest =>
            {
                *signature = Some(credential.restore(self.upstream));
            }
            Some(_) => self.changed(),
            None => {}
        }
    }

    fn parts(&self, parts: &mut Vec<Part>) {
        let mut index = 0;
        let mut floor = 0;
        while index < parts.len() {
            let part = &mut parts[index];
            match &mut part.body {
                Content::ToolCall(call) => self.call(call),
                Content::ToolResult(result) => {
                    let id = result.call_id.as_deref().unwrap_or_default();
                    self.result(id, &mut result.signature);
                }
                _ => {}
            }
            let signed = part.signature.is_some();
            if let Some(carried) = self.open(&mut part.signature) {
                let Carried::Part {
                    length,
                    credential,
                    digest,
                    ..
                } = carried
                else {
                    self.changed();
                    index += 1;
                    continue;
                };
                let found = match &parts[index].body {
                    Content::Text(_) => self.text(parts, floor, index, length, &digest),
                    body => part_content(body)
                        .is_some_and(|content| self.safe.digest(&content) == digest)
                        .then_some(index),
                };
                match found {
                    Some(at) => {
                        parts[at].signature = Some(credential.restore(self.upstream));
                        index = at;
                    }
                    None => self.changed(),
                }
            }
            index += 1;
            if signed {
                floor = index;
            }
        }
    }

    /// Finds the signed text at the end of the texts up to `index`, and gives it a part of
    /// its own.
    fn text(
        &self,
        parts: &mut Vec<Part>,
        floor: usize,
        index: usize,
        length: usize,
        digest: &str,
    ) -> Option<usize> {
        let size = |part: &Part| match &part.body {
            Content::Text(text) if part.signature.is_none() => Some(text.len()),
            _ => None,
        };
        let mut first = index;
        let mut have = size(&parts[index])?;
        while have < length && first > floor {
            let Some(size) = size(&parts[first - 1]) else {
                break;
            };
            have += size;
            first -= 1;
        }
        let mut all = String::with_capacity(have);
        for part in &parts[first..=index] {
            if let Content::Text(text) = &part.body {
                all.push_str(text);
            }
        }
        let at = have.checked_sub(length)?;
        if self.safe.digest(all.get(at..)?.as_bytes()) != digest {
            return None;
        }
        let signed = all.split_off(at);
        let mut last = parts
            .drain(first..=index)
            .fold(None, |last: Option<Part>, part| {
                let mut citations = last.map(|last| last.citations).unwrap_or_default();
                citations.extend(part.citations);
                Some(Part { citations, ..part })
            })?;
        last.body = Content::Text(signed);
        parts.insert(first, last);
        if all.is_empty() {
            return Some(first);
        }
        parts.insert(first, text(all));
        Some(first + 1)
    }

    /// Calls keep their ID on the way, wherever the client put the carrier.
    fn calls(&self, items: &mut [Item], carried: Vec<(Option<String>, Credential, String)>) {
        if carried.is_empty() {
            return;
        }
        let mut known: HashMap<String, VecDeque<usize>> = HashMap::new();
        for (index, item) in items.iter().enumerate() {
            if let ItemBody::ToolCall(call) = &item.body
                && let Some(id) = &call.call_id
            {
                known.entry(id.clone()).or_default().push_back(index);
            }
        }
        for (id, credential, digest) in carried {
            let index = id
                .and_then(|id| known.get_mut(&id))
                .and_then(VecDeque::pop_front);
            let call = index.and_then(|index| match &mut items[index].body {
                ItemBody::ToolCall(call) => Some(call),
                _ => None,
            });
            match call {
                Some(call) if self.safe.call(call) == digest => {
                    call.signature = Some(credential.restore(self.upstream));
                }
                _ => self.changed(),
            }
        }
    }

    /// Return whether the item is still what the client was given.
    fn code(&self, items: &mut [Item], carried: Carried) -> bool {
        let Carried::Code {
            id: known,
            code,
            result,
            language: native,
            outcome,
            digest,
        } = carried
        else {
            return false;
        };
        let item = items
            .iter_mut()
            .find(|item| item.id.as_ref() == Some(&known));
        let Some(Item {
            status: Some(status),
            body: ItemBody::Message(message),
            ..
        }) = item
        else {
            return false;
        };
        let content = code_content(Some(status), &message.content);
        if content.is_none_or(|content| self.safe.digest(&content) != digest) {
            return false;
        }
        let credentials = [code, result];
        for (part, credential) in message.content.iter_mut().zip(credentials) {
            match (&mut part.body, &outcome) {
                (Content::ExecutableCode { language, .. }, _) => language.clone_from(&native),
                (Content::CodeResult { outcome, .. }, Some(native)) => outcome.clone_from(native),
                _ => {}
            }
            part.signature = credential.map(|credential| credential.restore(self.upstream));
        }
        true
    }

    fn texts(&self, items: &mut [Item], mut slices: Vec<Slice>, removed: &mut [bool]) {
        while let Some(last) = slices.last() {
            let turn = answer(items, last.carrier);
            let first = slices.partition_point(|slice| slice.carrier < turn.start);
            let mut slices = slices.split_off(first);
            slices.sort_by_key(|slice| (slice.start, slice.length));
            let mut spans = Vec::new();
            let mut end = 0;
            for index in turn {
                let ItemBody::Message(message) = &items[index].body else {
                    continue;
                };
                for (part, content) in message.content.iter().enumerate() {
                    if let Content::Text(text) = &content.body {
                        // Signed text was counted without them.
                        if self.listed && Listing::wrote(text) {
                            continue;
                        }
                        let start = end;
                        end += text.len();
                        spans.push(Span {
                            item: index,
                            part,
                            range: start..end,
                        });
                    }
                }
            }
            // From the end, so that the positions before stay valid.
            for slice in slices.into_iter().rev() {
                self.slice(items, &spans, slice, removed);
            }
        }
    }

    fn slice(&self, items: &mut [Item], spans: &[Span], slice: Slice, removed: &mut [bool]) {
        let Slice {
            carrier,
            start,
            length,
            credential,
            digest,
        } = slice;
        let signature = Some(credential.restore(self.upstream));
        // The first text that reaches the signed one. Empty text follows its neighbor.
        let at = spans.partition_point(|span| span.range.end < start + length);
        let span = spans
            .get(at)
            .filter(|span| span.range.start <= start && span.range.end >= start + length);
        if length == 0 && span.is_none_or(|span| span.range.end != start) {
            if self.safe.digest(b"") != digest {
                return self.changed();
            }
            let mut part = text("");
            part.signature = signature;
            items[carrier] = item(ItemBody::Message(message(Role::Assistant, vec![part])));
            removed[carrier] = false;
            return;
        }
        let parts = span.and_then(|span| match &mut items[span.item].body {
            ItemBody::Message(message) => Some((span, &mut message.content)),
            _ => None,
        });
        let Some((span, parts)) = parts else {
            return self.changed();
        };
        let Some(Content::Text(all)) = parts.get_mut(span.part).map(|part| &mut part.body) else {
            return self.changed();
        };
        let begin = start - span.range.start;
        let signed = all.get(begin..begin + length);
        if signed.is_none_or(|signed| self.safe.digest(signed.as_bytes()) != digest) {
            return self.changed();
        }
        let tail = all.split_off(begin + length);
        let own = all.split_off(begin);
        let mut at = span.part;
        if !tail.is_empty() {
            parts.insert(at + 1, text(tail));
        }
        if begin == 0 {
            parts[at].body = Content::Text(own);
        } else {
            at += 1;
            parts.insert(at, text(own));
        }
        parts[at].signature = signature;
    }
}

/// The items of one answer. Results and the messages of others end it.
fn answer(items: &[Item], within: usize) -> Range<usize> {
    let own = |item: &Item| match &item.body {
        ItemBody::Message(message) => matches!(message.role, Role::Assistant),
        ItemBody::Reasoning(_) | ItemBody::ToolCall(_) => true,
        _ => false,
    };
    let before = items[..within].iter().rev().take_while(|item| own(item));
    let after = items[within..].iter().take_while(|item| own(item));
    within - before.count()..within + after.count()
}

/// None if the text was not made of these parts.
fn split(text: &str, lengths: &[usize], summary: bool) -> Option<Vec<String>> {
    let mut rest = text;
    let mut out = Vec::with_capacity(lengths.len());
    for (index, length) in lengths.iter().enumerate() {
        if summary && index > 0 {
            rest = rest.strip_prefix(SEPARATOR)?;
        }
        let (part, left) = rest.split_at_checked(*length)?;
        out.push(part.to_owned());
        rest = left;
    }
    rest.is_empty().then_some(out)
}
