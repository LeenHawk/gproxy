//! What users see of their own activity, and what the audit log says of it.
use super::{Action, Resource, Result, Session, SignIn, Who, allow, now_ms};
use crate::{
    billing::{Access, Identity},
    config::Document,
    management::ManagementError,
    store::{
        LogAccess,
        identity::{Authorization, Operator},
    },
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Section, entry and field.
const DEPTH: usize = 3;
const MAX_CHANGES: usize = 40;

impl SignIn {
    /// The user, and the key they signed in with.
    pub fn actor(&self) -> (&str, Option<&str>) {
        match &self.who {
            Who::User(id) => (id, None),
            Who::Key(caller) => {
                let Identity {
                    user_id, access, ..
                } = &caller.identity;
                let key = match access {
                    Access::Key(id) => Some(id.as_str()),
                    _ => None,
                };
                (user_id, key)
            }
        }
    }
}

impl Session {
    /// The user's own requests as the selected account.
    pub fn own_requests(&self) -> Result<LogAccess<'_>> {
        let resource = Resource {
            id: None,
            organization: self.organization_id(),
            user: Some(self.user_id()),
        };
        allow(&self.policy_caller()?, Action::ViewUsage, resource)?;
        Ok(LogAccess::from(&self.caller.identity))
    }

    fn account_owner(&self) -> Result<&str> {
        self.interactive()
            .then(|| self.user_id())
            .ok_or(ManagementError::Forbidden)
    }

    /// The applications the user authorized for any account.
    pub async fn authorizations(&self) -> Result<Vec<Authorization>> {
        let user = self.account_owner()?;
        Ok(self.store.authorizations(user, now_ms()?).await?)
    }

    /// Returns the ID of the application.
    pub async fn revoke_authorization(&self, id: &str) -> Result<String> {
        let operator = Operator::User(self.account_owner()?);
        Ok(self.store.revoke_grant(operator, id).await?)
    }

    /// Paths of what a document changes. Only names and IDs, never values.
    pub fn changes(&self, next: &Document) -> Result<String> {
        let (_, snapshot) = self.managed()?;
        let value = |document| serde_json::to_value(document).unwrap_or_default();
        let mut paths = Vec::new();
        compare(
            "",
            &value(&snapshot.document),
            &value(next),
            DEPTH,
            &mut paths,
        );
        let more = paths.len() > MAX_CHANGES;
        paths.truncate(MAX_CHANGES);
        if more {
            paths.push("…".into());
        }
        Ok(paths.join(", "))
    }
}

/// The entries of an object, or of a list whose entries all have an ID.
fn entries(value: &Value) -> Option<BTreeMap<&str, &Value>> {
    match value {
        Value::Object(map) => Some(
            map.iter()
                .map(|(name, value)| (name.as_str(), value))
                .collect(),
        ),
        Value::Array(list) => list
            .iter()
            .map(|entry| Some((entry.get("id")?.as_str()?, entry)))
            .collect(),
        _ => None,
    }
}

fn compare(path: &str, before: &Value, after: &Value, depth: usize, paths: &mut Vec<String>) {
    if before == after {
        return;
    }
    let parts = (depth > 0).then(|| entries(before).zip(entries(after)));
    let Some((old, new)) = parts.flatten() else {
        paths.push(path.to_owned());
        return;
    };
    let count = paths.len();
    let names: BTreeSet<_> = old.keys().chain(new.keys()).collect();
    for name in names {
        let path = if path.is_empty() {
            (*name).to_owned()
        } else {
            format!("{path}/{name}")
        };
        match (old.get(name), new.get(name)) {
            (Some(before), Some(after)) => compare(&path, before, after, depth - 1, paths),
            _ => paths.push(path),
        }
    }
    if paths.len() == count {
        // Only the order changed.
        paths.push(path.to_owned());
    }
}
