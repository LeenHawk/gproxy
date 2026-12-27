use super::{Carried, Credential, SEPARATOR, Safe, code_content, part_content, shown};
use crate::generation::{
    Report, id,
    response::{
        CODE, call_id_for_claude,
        items::{flatten, for_client, item, thought},
    },
    stream::Options,
};
use gyrcora_ir::generation::{
    Content, Item, ItemBody, Message, Output, Part, Sealed, Thought, ToolCall, ToolResult,
};
use gyrcora_protocol::Dialect::{self, *};

/// Seals the credentials of a complete response for its client.
pub(in crate::generation) fn protect(
    output: &mut Output,
    client: Dialect,
    upstream: Dialect,
    options: &Options,
    report: &Report,
) {
    let Some(writer) = Writer::new(client, upstream, options, report) else {
        return;
    };
    for candidate in &mut output.candidates {
        let mut out = Vec::with_capacity(candidate.items.len());
        let mut waiting = Vec::new();
        let mut start = 0;
        let mut items = flatten(std::mem::take(&mut candidate.items));
        if client == OpenAiResponses {
            items = items.into_iter().flat_map(code_apart).collect();
        }
        for item in items {
            out.append(&mut waiting);
            let mut around = Around::default();
            let item = writer.item(item, &mut start, &mut around);
            out.append(&mut around.before);
            out.push(item);
            out.append(&mut around.after);
            waiting = around.later;
        }
        writer.late(!waiting.is_empty());
        candidate.items = out;
    }
}

/// Items that carry a credential of the one between them.
#[derive(Default)]
pub(super) struct Around {
    pub before: Vec<Item>,
    pub after: Vec<Item>,
    /// Only written if something else follows.
    pub later: Vec<Item>,
}

#[derive(Clone)]
pub(super) struct Writer {
    safe: Safe,
    client: Dialect,
    /// The client asked for encrypted reasoning, or always keeps it.
    included: bool,
    report: Report,
}

impl Writer {
    pub fn new(
        client: Dialect,
        upstream: Dialect,
        options: &Options,
        report: &Report,
    ) -> Option<Self> {
        let included = client != OpenAiResponses || options.encrypted;
        // Without it, the only credential in the response is one a Chat upstream passed on.
        if !included && upstream != OpenAiChat {
            return None;
        }
        Some(Self {
            safe: Safe(options.replay.vault()?.clone()),
            client,
            included,
            report: report.clone(),
        })
    }

    /// Whether signed calls need an item of their own next to them.
    pub fn apart(&self) -> bool {
        self.included && matches!(self.client, Claude | OpenAiResponses)
    }

    /// Whether the client sees raw reasoning next to its summary.
    pub fn both(&self) -> bool {
        self.client == OpenAiResponses
    }

    pub fn late(&self, present: bool) {
        if present {
            self.report.loss(
                "signature",
                "the client has no place for a signature on the end of the answer",
            );
        }
    }

    pub fn item(&self, mut item: Item, start: &mut usize, around: &mut Around) -> Item {
        match &mut item.body {
            ItemBody::Reasoning(thought) => {
                thought.text.retain(|text| !text.is_empty());
                thought.summary.retain(|text| !text.is_empty());
                let summary = thought.text.is_empty();
                self.thought(&item.id, thought, summary);
            }
            ItemBody::ToolCall(call) => around.before.extend(self.call(call)),
            ItemBody::ToolResult(result) => self.result(result),
            ItemBody::Message(message) => {
                if self.client == OpenAiResponses {
                    around
                        .after
                        .extend(self.code(&mut item.id, &mut message.content));
                }
                for part in &mut message.content {
                    // Streams keep hosted calls and their results in one message.
                    match &mut part.body {
                        Content::ToolCall(call) => around.before.extend(self.call(call)),
                        Content::ToolResult(result) => self.result(result),
                        _ => {}
                    }
                    let carrier = self.part(part, *start);
                    match self.client {
                        // Text cannot be followed by thinking at the end of an answer.
                        Claude => around.later.extend(carrier),
                        _ => around.after.extend(carrier),
                    }
                    if let Content::Text(text) = &part.body {
                        *start += text.len();
                    }
                }
            }
            _ => {}
        }
        item
    }

    pub fn thought(&self, id: &Option<String>, thought: &mut Thought, summary: bool) {
        let native = |sealed: &Option<Sealed>| matches!(sealed, Some(sealed) if sealed.source.format == OpenAiResponses.as_str());
        if !self.included && !native(&thought.encrypted) {
            return;
        }
        let encrypted = thought.encrypted.take().and_then(Credential::new);
        let redacted = thought.redacted.take().and_then(Credential::new);
        if encrypted.is_none() && redacted.is_none() {
            return;
        }
        let texts = if summary {
            &thought.summary
        } else {
            &thought.text
        };
        let text = shown(texts, summary);
        let format = encrypted.as_ref().or(redacted.as_ref()).map(|c| &c.format);
        let format = match (self.client, format) {
            (OpenAiChat, Some(format)) => format.clone(),
            (client, _) => client.as_str().to_owned(),
        };
        let hidden = match self.client {
            Claude => text.is_empty(),
            OpenAiChat => encrypted.is_none(),
            _ => false,
        };
        let carried = Carried::Thought {
            id: id.clone(),
            encrypted,
            redacted,
            texts: texts.iter().map(String::len).collect(),
            summary,
            digest: self.safe.digest(text.as_bytes()),
        };
        let sealed = self.seal(&format, &carried);
        match hidden {
            true => thought.redacted = sealed,
            false => thought.encrypted = sealed,
        }
    }

    /// Return the item that carries the signature if the call itself cannot.
    pub fn call(&self, call: &mut ToolCall) -> Option<Item> {
        if !self.included || (self.client != Gemini && !for_client(call)) {
            return None;
        }
        let credential = Credential::new(call.signature.take()?)?;
        let id = call.call_id.get_or_insert_with(|| id("call_"));
        let id = match self.client {
            Claude => call_id_for_claude(id.clone()),
            _ => id.clone(),
        };
        let carried = Carried::Call {
            id: Some(id),
            credential,
            digest: self.safe.call(call),
        };
        if self.apart() {
            return self.carrier(&carried, self.client.as_str());
        }
        // Both Chat and Gemini only know signed calls of Gemini.
        call.signature = self.seal(Gemini.as_str(), &carried);
        None
    }

    fn result(&self, result: &mut ToolResult) {
        if self.client != Gemini {
            return;
        }
        let id = result.call_id.as_deref().unwrap_or_default();
        let digest = self.safe.digest(id.as_bytes());
        if let Some(credential) = result.signature.take().and_then(Credential::new) {
            let carried = Carried::Result { credential, digest };
            result.signature = self.seal(Gemini.as_str(), &carried);
        }
    }

    /// The client knows code by the ID of its item, which has to be chosen here.
    fn code(&self, item_id: &mut Option<String>, parts: &mut [Part]) -> Option<Item> {
        if !self.included || parts.iter().all(|part| part.signature.is_none()) {
            return None;
        }
        let digest = self.safe.digest(&code_content(None, parts)?);
        let (first, rest) = parts.split_first_mut()?;
        let Content::ExecutableCode { language, .. } = &first.body else {
            return None;
        };
        let language = language.clone();
        let mut result = rest.first_mut();
        let outcome = result.as_ref().and_then(|part| match &part.body {
            Content::CodeResult { outcome, .. } => Some(outcome.clone()),
            _ => None,
        });
        let id = id(CODE);
        *item_id = Some(id.clone());
        let carried = Carried::Code {
            id,
            code: first.signature.take().and_then(Credential::new),
            result: result
                .as_mut()
                .and_then(|part| part.signature.take())
                .and_then(Credential::new),
            language,
            outcome,
            digest,
        };
        self.carrier(&carried, self.client.as_str())
    }

    pub fn part(&self, part: &mut Part, start: usize) -> Option<Item> {
        let text = matches!(part.body, Content::Text(_));
        if !self.included || (self.client != Gemini && !text) {
            return None;
        }
        let signature = part.signature.take()?;
        let Some(content) = part_content(&part.body) else {
            self.report
                .loss("signature", "the signed content cannot be recognized later");
            return None;
        };
        let credential = Credential::new(signature)?;
        let format = credential.format.clone();
        let carried = Carried::Part {
            start,
            length: if text { content.len() } else { 0 },
            credential,
            digest: self.safe.digest(&content),
        };
        match self.client {
            Gemini => {
                part.signature = self.seal(Gemini.as_str(), &carried);
                None
            }
            OpenAiChat => self.carrier(&carried, &format),
            client => self.carrier(&carried, client.as_str()),
        }
    }

    /// The native credential never takes the place of one that could not be sealed.
    fn seal(&self, format: &str, carried: &Carried) -> Option<Sealed> {
        let sealed = self.safe.seal(format, carried);
        if sealed.is_none() {
            self.report
                .loss("signature", "the gateway could not seal the credential");
        }
        sealed
    }

    fn carrier(&self, carried: &Carried, format: &str) -> Option<Item> {
        let sealed = Some(self.seal(format, carried)?);
        let mut thought = thought();
        match self.client {
            Claude => thought.redacted = sealed,
            _ => thought.encrypted = sealed,
        }
        Some(item(ItemBody::Reasoning(thought)))
    }
}

/// Gives code and its result an item of their own, as in a stream.
fn code_apart(item: Item) -> Vec<Item> {
    let is_code = |part: &Part| matches!(part.body, Content::ExecutableCode { .. });
    let message = match item.body {
        ItemBody::Message(message) if message.content.iter().any(is_code) => message,
        _ => return vec![item],
    };
    let mut groups: Vec<Vec<Part>> = Vec::new();
    for part in message.content {
        let joins = groups.last().is_some_and(|group| match &part.body {
            Content::ExecutableCode { .. } => false,
            Content::CodeResult { .. } => group.len() == 1 || !is_code(&group[0]),
            _ => !is_code(&group[0]),
        });
        match groups.last_mut() {
            Some(group) if joins => group.push(part),
            _ => groups.push(vec![part]),
        }
    }
    let mut id = item.id;
    let items = groups.into_iter().map(|content| Item {
        id: id.take_if(|_| !is_code(&content[0])),
        status: item.status.clone(),
        body: ItemBody::Message(Message {
            role: gyrcora_ir::generation::Role::Assistant,
            name: message.name.clone(),
            phase: message.phase.clone(),
            content,
        }),
    });
    items.collect()
}

/// The length of the readable text that the lengths of its parts add up to.
pub(super) fn total(texts: &[usize], summary: bool) -> usize {
    let separators = if summary {
        texts.len().saturating_sub(1)
    } else {
        0
    };
    texts.iter().sum::<usize>() + separators * SEPARATOR.len()
}
