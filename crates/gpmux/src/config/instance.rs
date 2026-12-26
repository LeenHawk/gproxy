//! How this gateway presents itself, also to visitors who are not signed in.
use super::Result;
use crate::management::ManagementError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct InstanceSettings {
    pub name: Option<String>,
    pub footer_text: Option<String>,
    /// Opened from the footer text.
    pub footer_url: Option<String>,
}

impl InstanceSettings {
    pub fn check(&self) -> Result<()> {
        let refuse = |field: &str, reason: &str| {
            Err(ManagementError::InvalidField {
                field: format!("instance.{field}"),
                reason: reason.into(),
            })
        };
        for (field, value, limit) in [
            ("name", &self.name, 64),
            ("footer_text", &self.footer_text, 300),
        ] {
            if let Some(text) = value
                && (text.trim().is_empty()
                    || text.chars().count() > limit
                    || text.chars().any(char::is_control))
            {
                return refuse(
                    field,
                    &format!("expected one line of 1 to {limit} characters"),
                );
            }
        }
        if let Some(text) = &self.footer_url
            && !url::Url::parse(text).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.username().is_empty()
                    && url.password().is_none()
            })
        {
            return refuse("footer_url", "expected an HTTP(S) URL without a user name");
        }
        Ok(())
    }
}
