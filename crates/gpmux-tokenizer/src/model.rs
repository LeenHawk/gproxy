use crate::{Backend, Source, Tokenizer};

pub(crate) fn is_gpt(model: &str) -> bool {
    let base = model.strip_prefix("ft:").unwrap_or(model);
    base.starts_with("gpt-")
        || base.starts_with("chatgpt-")
        || base.starts_with("codex-mini")
        || matches!(base, "o1" | "o3" | "o4")
        || ["o1-", "o3-", "o4-"]
            .iter()
            .any(|prefix| base.starts_with(prefix))
}

pub(crate) fn gpt_encoding(model: &str) -> Option<Tokenizer> {
    if !is_gpt(model) {
        return None;
    }
    // Known models use tiktoken's mapping (including GPT-OSS). New GPT names
    // continue using tiktoken with the modern default vocabulary.
    let (bpe, source) = match tiktoken_rs::bpe_for_model(model) {
        Ok(bpe) => (bpe, Source::Tiktoken),
        Err(_) => (
            tiktoken_rs::o200k_base_singleton(),
            Source::TiktokenFallback,
        ),
    };
    Some(Tokenizer {
        backend: Backend::Tiktoken(bpe),
        source,
    })
}
