use crate::{IssuerError, Result};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use percent_encoding::percent_decode_str;
use sha2::{Digest, Sha256};

const USER_CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const USER_CODE_LENGTH: usize = 8;

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| {
        IssuerError::server_error("randomness unavailable").with_source(e.to_string())
    })?;
    Ok(bytes)
}

pub(crate) fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

pub(crate) fn required<'a>(value: Option<&'a str>, name: &str) -> Result<&'a str> {
    value
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| IssuerError::invalid_request(format!("{name} is required")))
}

pub(crate) fn secret() -> Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(random_bytes::<32>()?))
}

pub(crate) fn digest(value: &str) -> [u8; 32] {
    Sha256::digest(value.as_bytes()).into()
}
fn s256(value: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest(value))
}

pub(crate) fn challenge(value: &str) -> Result<()> {
    if value.len() != 43 || URL_SAFE_NO_PAD.decode(value).is_err() {
        return Err(IssuerError::invalid_request(
            "expected an S256 code_challenge",
        ));
    }
    Ok(())
}

pub(crate) fn registered_redirect(registered: &[String], uri: &str) -> Result<()> {
    if registered.iter().any(|r| {
        r == uri || loopback_redirect(r).is_some_and(|v| Some(v) == loopback_redirect(uri))
    }) {
        Ok(())
    } else {
        Err(IssuerError::invalid_request("unregistered redirect_uri"))
    }
}

fn loopback_redirect(uri: &str) -> Option<(&str, &str)> {
    for host in ["http://127.0.0.1", "http://[::1]"] {
        if let Some(rest) = uri.strip_prefix(host) {
            let (port, path) = rest.split_once('/')?;
            if !port.is_empty() {
                let port = port.strip_prefix(':')?;
                if port.is_empty()
                    || !port.bytes().all(|byte| byte.is_ascii_digit())
                    || port.parse::<u16>().is_err()
                {
                    return None;
                }
            }
            return Some((host, path));
        }
    }
    None
}

pub(crate) fn verify_challenge(verifier: &str, challenge: &str) -> Result<()> {
    if !(43..=128).contains(&verifier.len())
        || !verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
    {
        return Err(IssuerError::invalid_grant(
            "code_verifier must be 43 to 128 unreserved characters",
        ));
    }
    if s256(verifier) != challenge {
        return Err(IssuerError::invalid_grant(
            "code_verifier does not match the code_challenge",
        ));
    }
    Ok(())
}

pub(crate) fn parse_scopes(scope: &str) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for token in scope.split_whitespace() {
        if !token
            .bytes()
            .all(|byte| (0x21..=0x7E).contains(&byte) && byte != b'"' && byte != b'\\')
        {
            return Err(IssuerError::invalid_scope("invalid scope token"));
        }
        if !out.iter().any(|seen| seen == token) {
            out.push(token.to_owned());
        }
    }
    Ok(out)
}

/// Omission selects everything already allowed; a request can only narrow it.
pub(crate) fn narrow(requested: &[String], allowed: &[String]) -> Option<Vec<String>> {
    if requested.is_empty() {
        return Some(allowed.to_vec());
    }
    requested
        .iter()
        .all(|value| allowed.contains(value))
        .then(|| requested.to_vec())
}

pub(crate) fn narrow_resources(requested: &[String], allowed: &[String]) -> Result<Vec<String>> {
    narrow(requested, allowed)
        .ok_or_else(|| IssuerError::invalid_target("resource is not allowed for this grant"))
}

pub(crate) fn narrow_scopes(requested: &str, allowed: &[String]) -> Result<Vec<String>> {
    narrow(&parse_scopes(requested)?, allowed)
        .ok_or_else(|| IssuerError::invalid_scope("scope is not allowed for this grant"))
}

/// RFC 6749 section 2.3.1: both parts are form-encoded before Basic encoding.
pub(crate) fn basic_credentials(header: &str) -> Option<(String, String)> {
    let (scheme, encoded) = header.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Basic") {
        return None;
    }
    let decoded = String::from_utf8(STANDARD.decode(encoded.trim()).ok()?).ok()?;
    let (id, secret) = decoded.split_once(':')?;
    let decode = |value: &str| {
        let value = value.replace('+', " ");
        Some(percent_decode_str(&value).decode_utf8().ok()?.into_owned())
    };
    Some((decode(id)?, decode(secret)?))
}

pub(crate) fn mint_user_code() -> Result<String> {
    let bytes = random_bytes::<USER_CODE_LENGTH>()?;
    Ok(bytes
        .iter()
        .map(|byte| USER_CODE_ALPHABET[usize::from(*byte) % USER_CODE_ALPHABET.len()] as char)
        .collect())
}

pub(crate) fn group_user_code(code: &str) -> String {
    let (head, tail) = code.split_at(code.len() / 2);
    format!("{head}-{tail}")
}

pub(crate) fn normalize_user_code(input: &str) -> String {
    input
        .chars()
        .map(|ch| ch.to_ascii_uppercase())
        .filter(|ch| ch.is_ascii() && USER_CODE_ALPHABET.contains(&(*ch as u8)))
        .collect()
}
