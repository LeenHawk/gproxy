//! The origin this instance is reached at from outside.
//!
//! Two sources name it: the settings row, which an operator edits at runtime,
//! and the host's boot configuration (an environment variable or a flag).
//! The settings row wins when it holds a value, as it does for the other
//! network settings; the boot value applies while the row holds none, so a
//! deployment configured only through its environment keeps working.
//!
//! One shared handle, because the readers live in different layers: core's
//! publication links, the host's issuer identifier and a channel completing a
//! credential must all see the same value, and see a change without a restart.
//! Every reload publishes the row's value into it.

use std::sync::Arc;

use arc_swap::ArcSwapOption;

use crate::{SdkError, SdkResult};

#[derive(Clone, Debug, Default)]
pub struct PublicBaseUrl(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    boot: Option<String>,
    setting: ArcSwapOption<String>,
}

impl PublicBaseUrl {
    /// A handle over the boot configuration's value. Surrounding space and a
    /// trailing slash are dropped; an empty value is none.
    pub fn new(boot: Option<&str>) -> Self {
        Self(Arc::new(Inner {
            boot: boot.and_then(trimmed),
            setting: ArcSwapOption::empty(),
        }))
    }

    /// The value in effect: the settings row's, else the boot configuration's.
    /// Never ends in a slash.
    pub fn get(&self) -> Option<String> {
        self.0
            .setting
            .load()
            .as_deref()
            .cloned()
            .or_else(|| self.0.boot.clone())
    }

    /// What the boot configuration said, whether or not it is in effect.
    pub fn boot(&self) -> Option<&str> {
        self.0.boot.as_deref()
    }

    /// Publish the settings row's value, as of the reload that read it.
    pub(crate) fn publish(&self, setting: Option<&str>) {
        self.0
            .setting
            .store(setting.and_then(trimmed).map(Arc::new));
    }

    /// Check a value an operator typed: an absolute `http` or `https` URL
    /// with a host, no userinfo, no query and no fragment. A path is allowed,
    /// for an instance served under one. Returned without a trailing slash;
    /// `None` for an empty value, which clears the setting.
    pub fn validate(value: Option<&str>) -> SdkResult<Option<String>> {
        let Some(value) = value.and_then(trimmed) else {
            return Ok(None);
        };
        let invalid = || {
            SdkError::invalid(
                "publicBaseUrl must be an absolute http(s) URL with a host and no query or fragment",
            )
        };
        let url = url::Url::parse(&value).map_err(|_| invalid())?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none_or(str::is_empty)
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || value.contains(char::is_whitespace)
        {
            return Err(invalid());
        }
        Ok(Some(value))
    }
}

fn trimmed(value: &str) -> Option<String> {
    let value = value.trim().trim_end_matches('/');
    (!value.is_empty()).then(|| value.to_owned())
}
