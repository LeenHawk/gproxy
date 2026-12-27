//! Tool names and call IDs as the target accepts them.
use gyrcora_ir::generation::ToolName;
use gyrcora_protocol::Dialect;

/// The function name a tool has on the target's wire, unless another tool takes it.
/// Names that already fit stay the same.
pub(crate) fn wire(dialect: Dialect, tool: &ToolName) -> String {
    let full = match &tool.namespace {
        Some(namespace) if dialect != Dialect::OpenAiResponses => {
            format!("{namespace}__{}", tool.name)
        }
        _ => tool.name.clone(),
    };
    match dialect {
        Dialect::Claude => fit(full, limit(dialect), |_| false),
        Dialect::Gemini => {
            let first = full.bytes().next();
            if first.is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_') {
                fit(full, 64, |byte| matches!(byte, b'.' | b':'))
            } else {
                fit(format!("_{full}"), 64, |byte| matches!(byte, b'.' | b':'))
            }
        }
        _ => fit(full, 64, |_| false),
    }
}

fn limit(dialect: Dialect) -> usize {
    match dialect {
        Dialect::Claude => 128,
        _ => 64,
    }
}

/// Another name for a tool whose own one is taken. The seed identifies the tool.
pub(crate) fn distinct(dialect: Dialect, name: &str, seed: u64) -> String {
    // Names on the wire are ASCII.
    let head = &name[..name.len().min(limit(dialect) - 17)];
    format!("{head}_{seed:016x}")
}

/// Call IDs only pair a call with its result, so a rewritten ID needs no way back.
pub(crate) fn call_id(dialect: Dialect, id: String) -> String {
    match dialect {
        Dialect::OpenAiChat => fit(id, 40, |byte| byte.is_ascii_graphic()),
        Dialect::OpenAiResponses => fit(id, 64, |byte| byte.is_ascii_graphic()),
        _ => fit(id, 128, |_| false),
    }
}

/// Keeps valid text. Otherwise replaces invalid characters, shortens it and appends a
/// hash of the original, so that different sources stay different.
fn fit(text: String, limit: usize, also: impl Fn(u8) -> bool) -> String {
    let valid =
        |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-') || also(byte);
    if text.len() <= limit && text.bytes().all(valid) {
        return text;
    }
    let mut out: String = text
        .bytes()
        .take(limit - 17)
        .map(|byte| if valid(byte) { char::from(byte) } else { '_' })
        .collect();
    out.push_str(&format!("_{:016x}", fnv(text.as_bytes())));
    out
}

/// FNV-1a. The result is part of the wire name, so it must not vary between builds.
pub(crate) fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}
